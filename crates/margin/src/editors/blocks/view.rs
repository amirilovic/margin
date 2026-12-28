//! The blocks view: each block formatted, edited in place.
//!
//! The code editor's text stays the document. This view parses it into blocks, draws them,
//! and turns every key, click and menu command into byte-range replacements of that text, made
//! through the code editor's state so its undo history, the selection chip, saving and the
//! agent's text tools see one document.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::AppContext as _;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontStyle, FontWeight, Hsla,
    InteractiveElement, IntoElement, ListAlignment, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, Subscription, Task, TextRun,
    UTF16Selection, UnderlineStyle, Window, actions, anchored, canvas, deferred, div, font, img,
    list, point, prelude::FluentBuilder, px,
};
use gpui_component::highlighter::SyntaxHighlighter;
use gpui_component::input::{self, EditorState, InputEvent, InputState};
use gpui_component::{Rope, Sizable as _};

use super::diagram;
use super::diagram_dialog::{DiagramDialog, DiagramDialogEvent};
use super::doc::{Block, Doc, Field, Kind, Spot, Style, WrapKind};
use super::edit::{self, Caret, Edit};
use super::field_text::{FieldColors, FieldText, Painted};
use crate::theme::{self, PAGE_WIDTH, Tokens};

mod link;
mod table_ui;

pub use link::{BlocksEnv, figure_modules};
use link::{GuestLink, Intent, Slash};
pub use table_ui::AlignColumnCenter;

pub const KEY_CONTEXT: &str = "BlocksView";

/// A code block's syntax colours, by byte range.
type Highlights = Vec<(Range<usize>, gpui::HighlightStyle)>;

actions!(
    blocks_view_keys,
    [
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        Newline,
        Backspace,
        DeleteWordBack,
        Delete,
        Indent,
        Outdent,
        Bold,
        Italic,
        InlineCode,
        Strike,
        Link,
        Escape,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let c = Some(KEY_CONTEXT);
    cx.bind_keys([
        crate::keys::binding(cx, "left", Left, c),
        crate::keys::binding(cx, "right", Right, c),
        crate::keys::binding(cx, "up", Up, c),
        crate::keys::binding(cx, "down", Down, c),
        crate::keys::binding(cx, "shift-left", SelectLeft, c),
        crate::keys::binding(cx, "shift-right", SelectRight, c),
        crate::keys::binding(cx, "shift-up", SelectUp, c),
        crate::keys::binding(cx, "shift-down", SelectDown, c),
        crate::keys::binding(cx, "alt-left", WordLeft, c),
        crate::keys::binding(cx, "alt-right", WordRight, c),
        crate::keys::binding(cx, "alt-shift-left", SelectWordLeft, c),
        crate::keys::binding(cx, "alt-shift-right", SelectWordRight, c),
        crate::keys::binding(cx, "cmd-left", LineStart, c),
        crate::keys::binding(cx, "cmd-right", LineEnd, c),
        crate::keys::binding(cx, "home", LineStart, c),
        crate::keys::binding(cx, "end", LineEnd, c),
        crate::keys::binding(cx, "cmd-shift-left", SelectLineStart, c),
        crate::keys::binding(cx, "cmd-shift-right", SelectLineEnd, c),
        crate::keys::binding(cx, "cmd-up", DocStart, c),
        crate::keys::binding(cx, "cmd-down", DocEnd, c),
        crate::keys::binding(cx, "cmd-shift-up", SelectDocStart, c),
        crate::keys::binding(cx, "cmd-shift-down", SelectDocEnd, c),
        // The Windows forms of the same moves. On macOS Ctrl+arrows belong to the system, so
        // these never fire there.
        crate::keys::binding(cx, "ctrl-left", WordLeft, c),
        crate::keys::binding(cx, "ctrl-right", WordRight, c),
        crate::keys::binding(cx, "ctrl-shift-left", SelectWordLeft, c),
        crate::keys::binding(cx, "ctrl-shift-right", SelectWordRight, c),
        crate::keys::binding(cx, "ctrl-home", DocStart, c),
        crate::keys::binding(cx, "ctrl-end", DocEnd, c),
        crate::keys::binding(cx, "ctrl-shift-home", SelectDocStart, c),
        crate::keys::binding(cx, "ctrl-shift-end", SelectDocEnd, c),
        crate::keys::binding(cx, "shift-home", SelectLineStart, c),
        crate::keys::binding(cx, "shift-end", SelectLineEnd, c),
        crate::keys::binding(cx, "enter", Newline, c),
        crate::keys::binding(cx, "shift-enter", Newline, c),
        crate::keys::binding(cx, "backspace", Backspace, c),
        crate::keys::binding(cx, "shift-backspace", Backspace, c),
        crate::keys::binding(cx, "alt-backspace", DeleteWordBack, c),
        crate::keys::binding(cx, "delete", Delete, c),
        crate::keys::binding(cx, "tab", Indent, c),
        crate::keys::binding(cx, "shift-tab", Outdent, c),
        crate::keys::binding(cx, "secondary-b", Bold, c),
        crate::keys::binding(cx, "secondary-i", Italic, c),
        crate::keys::binding(cx, "secondary-e", InlineCode, c),
        crate::keys::binding(cx, "secondary-shift-x", Strike, c),
        crate::keys::binding(cx, "secondary-k", Link, c),
        crate::keys::binding(cx, "escape", Escape, c),
        crate::keys::binding(cx, "secondary-z", input::Undo, c),
        crate::keys::binding(cx, "secondary-shift-z", input::Redo, c),
        crate::keys::binding(cx, "secondary-x", input::Cut, c),
        crate::keys::binding(cx, "secondary-c", input::Copy, c),
        crate::keys::binding(cx, "secondary-v", input::Paste, c),
        crate::keys::binding(cx, "secondary-a", input::SelectAll, c),
        crate::keys::binding(cx, "secondary-f", input::Search, c),
        crate::keys::binding(cx, "secondary-g", crate::menus::FindNext, c),
        crate::keys::binding(cx, "secondary-shift-g", crate::menus::FindPrevious, c),
    ]);
    table_ui::bind_keys(cx);
}

/// The find bar, or the link address bar.
struct Bar {
    input: Entity<InputState>,
    kind: BarKind,
    _subscription: Subscription,
}

#[derive(Clone, PartialEq)]
enum BarKind {
    Find {
        matches: Vec<(Spot, Range<usize>)>,
        current: usize,
    },
    Link {
        spot: Spot,
        range: Range<usize>,
        generation: u64,
    },
}

#[derive(Clone)]
struct DraggedBlock {
    ix: usize,
    label: SharedString,
}

impl Render for DraggedBlock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        div()
            .px(px(10.))
            .py(px(4.))
            .max_w(px(360.))
            .rounded(px(6.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .shadow(theme::popover_shadow(t))
            .text_size(px(13.))
            .text_color(t.text_2)
            .overflow_hidden()
            .child(self.label.clone())
    }
}

pub enum BlocksViewEvent {
    /// The person asked for the source (a click in a block only the source can edit).
    ShowSource,
    /// The extension stopped. The text is safe in the editor, which shows it as source.
    Stopped(String),
}

pub struct BlocksView {
    state: Entity<EditorState>,
    doc: Doc,
    /// The extension that parses the text and answers what the person does.
    link: GuestLink,
    list: ListState,
    focus: FocusHandle,
    anchor: usize,
    head: usize,
    hint: Option<Spot>,
    goal_x: Option<Pixels>,
    painted: Rc<RefCell<Vec<Painted>>>,
    caret_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    slash: Option<Slash>,
    hovered: Option<usize>,
    /// The pointer is on a table's `+` bar, which covers the view's own hover area.
    on_table_bar: bool,
    selecting: bool,
    marked: Option<Range<usize>>,
    typing: bool,
    base_dir: Option<PathBuf>,
    highlights: RefCell<HashMap<(String, String), Highlights>>,
    bar: Option<Bar>,
    /// When the view was made, until its first frame is logged.
    created: Option<std::time::Instant>,
    /// Counts parses, so work that waited (the link bar, the Open panel) can tell the text
    /// changed under it.
    generation: u64,
    /// Rendered figures by source and theme.
    diagrams: diagram::Cache<diagram::Outcome>,
    /// The diagram block whose source shows below it for editing.
    diagram_open: Option<usize>,
    /// Each diagram block's last good drawing, shown while its source has an error.
    diagram_last: HashMap<usize, (diagram::Key, diagram::Svg)>,
    /// The pixels of diagrams at the sizes blocks show them, with a cap in bytes.
    rasters: diagram::Rasters,
    /// Counts frames, to tell which rasters the last frames drew.
    frame: u64,
    /// The window's device pixels per logical pixel at the last frame.
    scale: f32,
    /// The render that waits for typing in the open diagram to pause.
    diagram_wait: Option<(diagram::Key, Task<()>)>,
    /// The list's width at the last layout, which diagrams scale down to.
    list_width: Pixels,
    /// The picture blocks drawn while their file was still loading, by block index. When the
    /// load ends the list measures the block again, since it keeps the height it measured.
    pending_pictures: HashMap<usize, PathBuf>,
    /// An expanded diagram, over the window.
    dialog: Option<(Entity<DiagramDialog>, Subscription)>,
    /// Expand was pressed before the diagram's first drawing came; it opens then.
    expand_pending: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BlocksViewEvent> for BlocksView {}

impl BlocksView {
    pub fn new(
        state: Entity<EditorState>,
        base_dir: Option<PathBuf>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let created = std::time::Instant::now();
        let text = state.read(cx).text().to_string();
        // The blocks come from the extension. Until it answers there are none.
        let doc = Doc::from_parts(&text, Vec::new());
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        let subscriptions = vec![
            cx.subscribe(&state, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sync_from_state(cx);
                }
            }),
            cx.observe(&state, |this: &mut Self, _, cx| this.sync_selection(cx)),
        ];
        let selected = state.read(cx).selected_range();
        Self {
            state,
            doc,
            link: GuestLink::default(),
            list,
            focus: cx.focus_handle(),
            anchor: selected.start,
            head: selected.end,
            hint: None,
            goal_x: None,
            painted: Rc::default(),
            caret_bounds: Rc::default(),
            slash: None,
            hovered: None,
            on_table_bar: false,
            selecting: false,
            marked: None,
            typing: false,
            base_dir,
            highlights: RefCell::default(),
            bar: None,
            created: Some(created),
            generation: 0,
            diagrams: diagram::Cache::new(64),
            diagram_open: None,
            diagram_last: HashMap::new(),
            rasters: diagram::Rasters::new(diagram::RASTER_CAP),
            frame: 0,
            scale: 2.,
            diagram_wait: None,
            list_width: px(0.),
            pending_pictures: HashMap::new(),
            dialog: None,
            expand_pending: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    pub fn set_base_dir(&mut self, dir: Option<PathBuf>) {
        self.base_dir = dir;
    }

    /// Whether the extension has read the document and answered for every change so far. For
    /// tests that wait for the worker.
    #[doc(hidden)]
    pub fn is_idle(&self) -> bool {
        self.link.opened && self.link.is_idle()
    }

    /// The table cell the caret is in, as (row, column). For tests.
    #[doc(hidden)]
    pub fn caret_cell(&self) -> Option<(usize, usize)> {
        let caret = self.caret()?;
        let Kind::Table { rows, .. } = &self.doc.blocks.get(caret.spot.block)?.kind else {
            return None;
        };
        super::table::cell_of(rows, caret.spot.field)
    }

    /// The block the caret is in, if there is a caret. For tests.
    #[doc(hidden)]
    pub fn caret_block(&self) -> Option<usize> {
        self.caret().map(|c| c.spot.block)
    }

    /// How many items the list holds. For tests.
    #[doc(hidden)]
    pub fn list_len(&self) -> usize {
        self.list.item_count()
    }

    /// Where field `field` of block `block` was drawn last. For tests.
    #[doc(hidden)]
    pub fn painted_bounds(&self, block: usize, field: usize) -> Option<Bounds<Pixels>> {
        self.painted_for(Spot { block, field }).map(|p| p.bounds)
    }

    /// The editor's own text, which the view's document must equal. For tests.
    #[doc(hidden)]
    pub fn editor_text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    /// Flips the task box of block `ix`, as a click does. For tests.
    #[doc(hidden)]
    pub fn toggle_task_for_tests(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_task(ix, window, cx);
    }

    /// Whether the slash menu is open. For tests.
    #[doc(hidden)]
    pub fn slash_open(&self) -> bool {
        self.slash.is_some()
    }

    /// The block the caret is in, for moving to the same place in source mode.
    pub fn caret_offset(&self) -> usize {
        self.head
    }

    /// Scrolls so the block holding source `offset` is in view.
    pub fn reveal_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        if let Some(ix) = self.doc.block_at(offset) {
            self.list.scroll_to_reveal_item(ix);
        }
        cx.notify();
    }

    /// Types `text` as the keyboard would, a newline as Return. For captures and tests.
    pub fn type_for_capture(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        for ch in text.chars() {
            if ch == '\n' {
                self.newline(window, cx);
            } else {
                self.replace_text_in_range(None, &ch.to_string(), window, cx);
            }
        }
    }

    /// Selects from source byte `anchor` to `head`, with the focus. For captures and tests.
    pub fn select_source(
        &mut self,
        anchor: usize,
        head: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.end_typing(cx);
        self.anchor = anchor.min(self.doc.src.len());
        self.set_head(head, None, true, cx);
    }

    /// The text changed under the view: an edit here, an undo, the agent, a reload.
    pub fn sync_from_state(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).text().to_string();
        if text != self.doc.src {
            // Changed from outside the view: offsets held for later no longer hold.
            self.outside_change(&text);
            self.conversion_none();
            self.slash = None;
            self.end_typing(cx);
        }
        self.sync_selection(cx);
        self.settle_diagram();
        cx.notify();
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let range = state.selected_range();
        let reversed = state.is_selection_reversed();
        let (anchor, head) = if reversed {
            (range.end, range.start)
        } else {
            (range.start, range.end)
        };
        if (anchor, head) != (self.anchor, self.head) {
            self.anchor = anchor.min(self.doc.src.len());
            self.head = head.min(self.doc.src.len());
            cx.notify();
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn caret(&self) -> Option<Caret> {
        let spot = self.doc.spot_for(self.head, self.hint)?;
        let at = self.doc.field(spot)?.to_display(self.head);
        Some(Caret { spot, at })
    }

    /// Moves the caret, or the selection's moving end with `extend`, to source `offset`.
    fn set_head(
        &mut self,
        offset: usize,
        spot: Option<Spot>,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        self.head = offset.min(self.doc.src.len());
        if !extend {
            self.anchor = self.head;
        }
        self.hint = spot;
        // A caret that lands on a diagram whose source is hidden selects the whole block.
        if !extend
            && let Some(ix) = self.closed_diagram_at(self.head)
            && let Some(block) = self.doc.blocks.get(ix)
        {
            self.anchor = block.range.start;
            self.head = block.range.end;
            self.hint = None;
        }
        self.settle_diagram();
        self.push_selection(cx);
        self.reveal_caret();
        self.check_slash();
        cx.notify();
    }

    fn push_selection(&mut self, cx: &mut Context<Self>) {
        let range = self.selection();
        let reversed = self.head < self.anchor;
        self.state.update(cx, |state, cx| {
            state.set_selected_range_with_direction(range, reversed, cx);
        });
    }

    fn reveal_caret(&mut self) {
        if let Some(caret) = self.caret() {
            self.list.scroll_to_reveal_item(caret.spot.block);
        }
    }

    pub fn end_typing(&mut self, cx: &mut Context<Self>) {
        if self.typing {
            self.typing = false;
            self.state.update(cx, |state, _| state.end_undo_group());
        }
    }

    /// Applies `edit` to the text as one undo step and puts the caret where it says. `notify`
    /// tells the guest about each change; an input's default edit goes with the input instead.
    fn write(&mut self, edit: &Edit, notify: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Undo shows typed signs only right after the typing that converted them.
        self.conversion_none();
        let state = self.state.clone();
        let changes = edit.ordered();
        state.update(cx, |state, cx| {
            state.begin_undo_group();
            for change in &changes {
                state.set_selected_range(change.range.clone(), cx);
                state.replace(change.text.clone(), window, cx);
            }
            state.end_undo_group();
        });
        for change in &changes {
            self.local_change(change.range.clone(), &change.text, notify);
        }
        if self.link.misfit {
            self.recover(window, cx);
        }
        let caret = edit.caret.min(self.doc.src.len());
        self.head = caret;
        self.anchor = caret.saturating_sub(edit.select_back);
        self.hint = None;
        self.goal_x = None;
        self.settle_diagram();
        self.push_selection(cx);
        self.reveal_caret();
        cx.notify();
    }

    /// An edit the view makes itself, such as the steps of an input method's composition.
    fn apply(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.write(&edit, true, window, cx);
    }

    /// Typed text, from the keyboard or the input method.
    fn type_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(Intent::Typed(text.to_string()), window, cx);
    }

    fn check_slash(&mut self) {
        let Some(slash) = &self.slash else { return };
        let valid = self.head > slash.at
            && self.doc.src.get(slash.at..slash.at + 1) == Some("/")
            && self.head <= self.doc.src.len()
            && self.anchor == self.head
            && {
                let query = &self.doc.src[slash.at + 1..self.head];
                !query.contains('\n') && !query.contains("  ")
            };
        if !valid {
            self.slash = None;
            return;
        }
        let query = &self.doc.src[slash.at + 1..self.head];
        let matches = slash.matches(query);
        if matches.is_empty() && query.ends_with(' ') {
            self.slash = None;
        } else if let Some(slash) = &mut self.slash {
            slash.selected = slash.selected.min(matches.len().saturating_sub(1));
        }
    }

    fn slash_query(&self) -> Option<String> {
        let slash = self.slash.as_ref()?;
        Some(self.doc.src.get(slash.at + 1..self.head)?.to_string())
    }

    /// The indexes of the menu's items that match what was typed after the `/`.
    fn slash_matches(&self) -> Vec<usize> {
        let query = self.slash_query().unwrap_or_default();
        self.slash
            .as_ref()
            .map(|s| s.matches(&query))
            .unwrap_or_default()
    }

    fn choose_slash(&mut self, item: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(slash) = self.slash.take() else {
            return;
        };
        let Some(chosen) = slash.items.get(item).cloned() else {
            return;
        };
        let (anchor, caret) = (slash.at, self.head);
        if chosen.wants_image {
            self.pick_image(chosen.id, anchor, caret, window, cx);
            return;
        }
        self.submit(
            Intent::Choose {
                id: chosen.id,
                anchor,
                caret,
                file: None,
            },
            window,
            cx,
        );
    }

    /// The Open panel for an image; the chosen file goes in as a path relative to the file.
    fn pick_image(
        &mut self,
        id: String,
        anchor: usize,
        caret: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Insert image".into()),
        });
        self.end_typing(cx);
        let base = self.base_dir.clone();
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let result = picked.await;
            crate::dialogs::log_failure(&result);
            let Ok(Ok(Some(paths))) = result else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let text = relative_path(&path, base.as_deref());
            let _ = this.update_in(cx, |this, window, cx| {
                // The text changed while the panel was open: the image goes in at the caret.
                let (anchor, caret) = if this.generation == generation {
                    (anchor, caret)
                } else {
                    (usize::MAX, this.head)
                };
                this.submit(
                    Intent::Choose {
                        id,
                        anchor,
                        caret,
                        file: Some(text),
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn move_horizontal(&mut self, back: bool, extend: bool, word: bool, cx: &mut Context<Self>) {
        self.end_typing(cx);
        self.goal_x = None;
        if !extend && self.leave_diagram(back, cx) {
            return;
        }
        let selection = self.selection();
        if !extend && !selection.is_empty() {
            let to = if back { selection.start } else { selection.end };
            self.set_head(to, None, false, cx);
            return;
        }
        let Some(caret) = self.caret() else { return };
        let Some(field) = self.doc.field(caret.spot) else {
            return;
        };
        let target = if back {
            if caret.at == 0 {
                None
            } else if word {
                Some(edit::previous_word(&field.text, caret.at))
            } else {
                Some(edit::previous_boundary(&field.text, caret.at))
            }
        } else if caret.at >= field.text.len() {
            None
        } else if word {
            Some(edit::next_word(&field.text, caret.at))
        } else {
            Some(edit::next_boundary(&field.text, caret.at))
        };
        match target {
            Some(at) => {
                let offset = if back {
                    field.source_for(at..at).start
                } else {
                    field.to_source(at)
                };
                self.set_head(offset, Some(caret.spot), extend, cx);
            }
            None => {
                if let Some(next) = self.doc.step(caret.spot, back)
                    && let Some(f) = self.doc.field(next)
                {
                    let offset = if back { f.end() } else { f.start() };
                    self.set_head(offset, Some(next), extend, cx);
                }
            }
        }
    }

    fn painted_for(&self, spot: Spot) -> Option<Painted> {
        self.painted
            .borrow()
            .iter()
            .rev()
            .find(|p| p.spot == spot)
            .cloned()
    }

    fn move_vertical(&mut self, up: bool, extend: bool, cx: &mut Context<Self>) {
        self.end_typing(cx);
        if let Some(slash) = &mut self.slash {
            let count = slash
                .matches(
                    self.doc
                        .src
                        .get(slash.at + 1..self.head)
                        .unwrap_or_default(),
                )
                .len();
            if count > 0 {
                slash.selected = if up {
                    (slash.selected + count - 1) % count
                } else {
                    (slash.selected + 1) % count
                };
                cx.notify();
                return;
            }
        }
        if !extend && self.leave_diagram(up, cx) {
            return;
        }
        let Some(caret) = self.caret() else { return };
        let Some(field) = self.doc.field(caret.spot).cloned() else {
            return;
        };
        let painted = self.painted_for(caret.spot);
        if let Some(p) = &painted {
            let pos = p.position_for(caret.at);
            let x = *self.goal_x.get_or_insert(pos.x);
            let line = p.line_height();
            let y = if up {
                pos.y - line / 2.
            } else {
                pos.y + line * 1.5
            };
            if y > p.bounds.top() && y < p.bounds.bottom() {
                let at = p.index_for(point(x, y));
                let goal = self.goal_x;
                self.set_head(field.to_source(at), Some(caret.spot), extend, cx);
                self.goal_x = goal;
                return;
            }
        }
        let Some(next) = self.doc.step(caret.spot, up) else {
            // Up on the first line goes to its start, down on the last to its end.
            let offset = if up { field.start() } else { field.end() };
            self.set_head(offset, Some(caret.spot), extend, cx);
            return;
        };
        let Some(next_field) = self.doc.field(next).cloned() else {
            return;
        };
        let goal = self.goal_x;
        let offset = match (self.painted_for(next), goal) {
            (Some(p), Some(x)) => {
                let y = if up {
                    p.bounds.bottom() - p.line_height() / 2.
                } else {
                    p.bounds.top() + p.line_height() / 2.
                };
                next_field.to_source(p.index_for(point(x, y)))
            }
            _ => {
                if up {
                    next_field.end()
                } else {
                    next_field.start()
                }
            }
        };
        self.set_head(offset, Some(next), extend, cx);
        self.goal_x = goal;
    }

    fn move_line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.end_typing(cx);
        let Some(caret) = self.caret() else { return };
        let Some(field) = self.doc.field(caret.spot).cloned() else {
            return;
        };
        let at = match self.painted_for(caret.spot) {
            Some(p) => {
                let pos = p.position_for(caret.at);
                let y = pos.y + p.line_height() / 2.;
                let x = if end {
                    p.bounds.right() + px(1000.)
                } else {
                    p.bounds.left() - px(1000.)
                };
                p.index_for(point(x, y))
            }
            None => {
                if end {
                    field.text.len()
                } else {
                    0
                }
            }
        };
        self.set_head(field.to_source(at), Some(caret.spot), extend, cx);
    }

    fn move_doc_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.end_typing(cx);
        let spot = if end {
            self.doc.spots().last()
        } else {
            self.doc.spots().next()
        };
        if let Some(spot) = spot
            && let Some(f) = self.doc.field(spot)
        {
            let offset = if end { f.end() } else { f.start() };
            self.set_head(offset, Some(spot), extend, cx);
            if end {
                self.list
                    .scroll_to_reveal_item(self.doc.blocks.len().saturating_sub(1));
            } else {
                self.list.scroll_to(gpui::ListOffset::default());
            }
        }
    }

    fn newline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash.is_some() {
            let matches = self.slash_matches();
            let selected = self.slash.as_ref().map_or(0, |s| s.selected);
            if let Some(&item) = matches.get(selected) {
                self.choose_slash(item, window, cx);
                return;
            }
            self.slash = None;
        }
        let Some(caret) = self.caret() else {
            self.type_text("\n", window, cx);
            return;
        };
        if self.table_enter(caret, window, cx) {
            return;
        }
        self.submit(Intent::Enter, window, cx);
    }

    fn backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.caret().is_none() {
            return;
        }
        self.submit(Intent::Backspace, window, cx);
        self.check_slash();
    }

    fn delete_word_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(caret) = self.caret() else { return };
        if !self.selection().is_empty() || caret.at == 0 {
            self.backspace(window, cx);
            return;
        }
        self.submit(Intent::DeleteWord, window, cx);
    }

    fn delete_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.caret().is_none() {
            return;
        }
        self.submit(Intent::Delete, window, cx);
    }

    fn tab(&mut self, outdent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(caret) = self.caret() else { return };
        let Some(block) = self.doc.blocks.get(caret.spot.block) else {
            return;
        };
        match &block.kind {
            Kind::Item { .. } | Kind::Code { .. } => self.submit(Intent::Tab(outdent), window, cx),
            Kind::Table { .. } => self.table_tab(caret, outdent, window, cx),
            _ => {}
        }
    }

    fn format(&mut self, kind: WrapKind, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.caret().is_none() {
            return;
        }
        self.submit(Intent::Wrap(kind, url.to_string()), window, cx);
    }

    /// ⌘K: asks for the address, then links the selection or the word at the caret.
    fn link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(caret) = self.caret() else { return };
        let Some(field) = self.doc.field(caret.spot) else {
            return;
        };
        let selection = self.selection();
        let range = if selection.is_empty() {
            edit::word_at(&field.text, caret.at)
        } else {
            field.to_display(selection.start.max(field.start()))
                ..field.to_display(selection.end.min(field.end()))
        };
        // A link already there: ⌘K removes it.
        if field.wrap_around(WrapKind::Link, &range).is_some() {
            self.format(WrapKind::Link, "", window, cx);
            return;
        }
        let clipboard = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| {
                t.starts_with("http://") || t.starts_with("https://") || t.starts_with("mailto:")
            })
            .unwrap_or_default();
        self.open_bar(
            BarKind::Link {
                spot: caret.spot,
                range,
                generation: self.generation,
            },
            "Link address",
            &clipboard,
            window,
            cx,
        );
    }

    fn open_bar(
        &mut self,
        kind: BarKind,
        placeholder: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.to_string();
        let value = value.to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.update_find(cx),
                InputEvent::PressEnter { shift, .. } => this.bar_enter(*shift, window, cx),
                _ => {}
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.bar = Some(Bar {
            input,
            kind,
            _subscription: subscription,
        });
        self.update_find(cx);
        cx.notify();
    }

    fn close_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bar.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn update_find(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.bar else { return };
        let BarKind::Find { .. } = bar.kind else {
            return;
        };
        let query = bar.input.read(cx).value().to_lowercase();
        let mut matches = Vec::new();
        if !query.is_empty() {
            for spot in self.doc.spots() {
                let Some(f) = self.doc.field(spot) else {
                    continue;
                };
                let text = f.text.to_lowercase();
                if text.len() != f.text.len() {
                    continue;
                }
                let mut from = 0;
                while let Some(at) = text[from..].find(&query) {
                    let start = from + at;
                    matches.push((spot, start..start + query.len()));
                    from = start + query.len().max(1);
                }
            }
        }
        // The first match after the caret.
        let head = self.head;
        let current = matches
            .iter()
            .position(|(spot, range)| {
                self.doc
                    .field(*spot)
                    .is_some_and(|f| f.to_source(range.start) >= head)
            })
            .unwrap_or(0);
        bar.kind = BarKind::Find { matches, current };
        cx.notify();
    }

    fn bar_enter(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &self.bar else { return };
        match bar.kind.clone() {
            BarKind::Find { .. } => self.find_step(back, false, cx),
            BarKind::Link {
                spot,
                range,
                generation,
            } => {
                let url = bar.input.read(cx).value().trim().to_string();
                self.close_bar(window, cx);
                // The text changed while the bar was open: the range may be gone.
                if url.is_empty() || generation != self.generation {
                    return;
                }
                let _ = (spot, range);
                self.submit(Intent::Wrap(WrapKind::Link, url), window, cx);
            }
        }
    }

    /// Selects the next (or previous) find match.
    fn find_step(&mut self, back: bool, advance: bool, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.bar else { return };
        let BarKind::Find { matches, current } = &mut bar.kind else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        let count = matches.len();
        let selected_is_current = matches.get(*current).is_some_and(|(spot, range)| {
            self.doc.field(*spot).is_some_and(|f| {
                f.source_for(range.clone())
                    == (self.anchor.min(self.head)..self.anchor.max(self.head))
            })
        });
        if advance || selected_is_current {
            *current = if back {
                (*current + count - 1) % count
            } else {
                (*current + 1) % count
            };
        }
        let (spot, range) = matches[*current].clone();
        if self.is_diagram(spot.block) {
            self.diagram_open = Some(spot.block);
        }
        if let Some(f) = self.doc.field(spot) {
            let source = f.source_for(range);
            self.anchor = source.start;
            self.head = source.end;
            self.hint = Some(spot);
            self.push_selection(cx);
            self.list.scroll_to_reveal_item(spot.block);
        }
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection();
        if selection.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(
            self.doc.src[selection].to_string(),
        ));
    }

    fn paste(&mut self, plain: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(Intent::Paste { match_style: plain }, window, cx);
    }

    fn undo(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_typing(cx);
        self.slash = None;
        // Right after an inline conversion, undo shows the typed signs: the guest says how.
        let hint = if redo { None } else { self.take_undo_hint() };
        let focus = self.state.read(cx).focus_handle(cx);
        if redo {
            focus.dispatch_action(&input::Redo, window, cx);
        } else {
            focus.dispatch_action(&input::Undo, window, cx);
        }
        self.sync_from_state(cx);
        if let Some(hint) = hint {
            let changes: Vec<edit::Change> = hint
                .changes
                .iter()
                .map(|c| edit::Change {
                    range: c.range.start as usize..c.range.end as usize,
                    text: c.text.clone(),
                })
                .collect();
            let fits = changes.iter().all(|c| c.range.end <= self.doc.src.len());
            if fits {
                self.apply(
                    Edit {
                        changes,
                        caret: hint.caret as usize,
                        select_back: hint.select_back as usize,
                    },
                    window,
                    cx,
                );
            }
        }
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash.take().is_some() {
            cx.notify();
            return;
        }
        if self.bar.is_some() {
            self.close_bar(window, cx);
            return;
        }
        if let Some(ix) = self.diagram_open.take() {
            self.select_block(ix, cx);
            return;
        }
        if self.anchor != self.head {
            self.anchor = self.head;
            self.push_selection(cx);
            cx.notify();
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.end_typing(cx);
        self.anchor = 0;
        self.head = self.doc.src.len();
        self.hint = None;
        self.push_selection(cx);
        cx.notify();
    }

    /// The field and shown offset under `position`, in window coordinates.
    fn hit(&self, position: Point<Pixels>) -> Option<(Spot, usize)> {
        let painted = self.painted.borrow();
        let inside = painted.iter().filter(|p| {
            position.y >= p.bounds.top() - px(4.) && position.y <= p.bounds.bottom() + px(4.)
        });
        let best = inside
            .min_by_key(|p| {
                let dx = if position.x < p.bounds.left() {
                    p.bounds.left() - position.x
                } else if position.x > p.bounds.right() {
                    position.x - p.bounds.right()
                } else {
                    px(0.)
                };
                (dx.as_f32() * 100.) as i64
            })
            .or_else(|| {
                painted.iter().min_by_key(|p| {
                    let dy = if position.y < p.bounds.top() {
                        p.bounds.top() - position.y
                    } else {
                        position.y - p.bounds.bottom()
                    };
                    (dy.as_f32().abs() * 100.) as i64
                })
            })?;
        Some((best.spot, best.index_for(position)))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.expand_pending = None;
        window.focus(&self.focus, cx);
        self.end_typing(cx);
        self.slash = None;
        let Some((spot, at)) = self.hit(event.position) else {
            return;
        };
        let Some(field) = self.doc.field(spot).cloned() else {
            return;
        };
        // ⌘-click opens a link.
        if event.modifiers.platform
            && let Some(url) = field
                .spans
                .iter()
                .find(|s| s.range.start <= at && at < s.range.end)
                .and_then(|s| s.url.clone())
        {
            cx.open_url(&url);
            return;
        }
        self.goal_x = None;
        match event.click_count {
            2 => {
                let word = edit::word_at(&field.text, at);
                self.anchor = field.source_for(word.clone()).start;
                self.set_head(field.to_source(word.end), Some(spot), true, cx);
            }
            n if n >= 3 => {
                self.anchor = field.start();
                self.set_head(field.end(), Some(spot), true, cx);
            }
            _ => {
                let offset = field.to_source(at);
                self.set_head(offset, Some(spot), event.modifiers.shift, cx);
                self.selecting = true;
            }
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        if let Some((spot, at)) = self.hit(event.position)
            && let Some(field) = self.doc.field(spot)
        {
            let offset = field.to_source(at);
            if offset != self.head {
                self.set_head(offset, Some(spot), true, cx);
            }
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn toggle_task(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.doc.blocks.get(ix).map(|b| b.range.start) else {
            return;
        };
        self.submit(Intent::ToggleTask(start), window, cx);
    }

    /// The `+` beside a block: a new empty paragraph below it, with the slash menu open.
    fn add_below(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(start) = self.doc.blocks.get(ix).map(|b| b.range.start) else {
            return;
        };
        self.submit(Intent::InsertAfter(start), window, cx);
    }

    fn drop_block(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let blocks = &self.doc.blocks;
        let Some(source) = blocks.get(from).map(|b| b.range.start) else {
            return;
        };
        // Before block `to`, or after the last block when `to` is past it.
        let (target, after) = match blocks.get(to) {
            Some(b) => (b.range.start, false),
            None => match blocks.last() {
                Some(b) => (b.range.start, true),
                None => return,
            },
        };
        self.submit(
            Intent::MoveBlock {
                source,
                target,
                after,
            },
            window,
            cx,
        );
    }

    fn colors(t: &Tokens) -> FieldColors {
        FieldColors {
            selection: t.selection,
            caret: t.accent,
            code_bg: t.fill,
            find: if t.is_dark() {
                gpui::rgba(0xffd60a40).into()
            } else {
                gpui::rgba(0xffcc0060).into()
            },
        }
    }

    /// The runs for a field's text.
    fn runs(field: &Field, base: &gpui::Font, size_color: Hsla, t: &Tokens) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut at = 0;
        let len = field.text.len();
        let plain = |len: usize| TextRun {
            len,
            font: base.clone(),
            color: size_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        for span in &field.spans {
            if span.range.start > at {
                runs.push(plain(span.range.start - at));
            }
            runs.push(styled_run(
                span.range.len(),
                span.style,
                base,
                size_color,
                t,
            ));
            at = span.range.end;
        }
        if at < len {
            runs.push(plain(len - at));
        }
        runs
    }

    fn field_element(
        &self,
        spot: Spot,
        field: &Field,
        runs: Vec<TextRun>,
        focused: bool,
        t: &Tokens,
    ) -> FieldText {
        let selection = self.selection();
        let (sel, empty_selected) = if selection.is_empty() {
            (None, false)
        } else if selection.start <= field.end() && selection.end >= field.start() {
            let start = if selection.start <= field.start() {
                0
            } else {
                field.to_display(selection.start)
            };
            let end = if selection.end >= field.end() {
                field.text.len()
            } else {
                field.to_display(selection.end)
            };
            let empty = field.text.is_empty()
                && selection.start <= field.start()
                && selection.end >= field.end();
            (Some(start..end), empty)
        } else {
            (None, false)
        };
        let caret = (focused && selection.is_empty())
            .then(|| self.caret())
            .flatten()
            .filter(|c| c.spot == spot)
            .map(|c| c.at);
        let code = field
            .spans
            .iter()
            .filter(|s| s.style.code)
            .map(|s| s.range.clone())
            .collect();
        let found = match self.bar.as_ref().map(|b| &b.kind) {
            Some(BarKind::Find { matches, .. }) => matches
                .iter()
                .filter(|(s, _)| *s == spot)
                .map(|(_, r)| r.clone())
                .collect(),
            _ => Vec::new(),
        };
        FieldText::new(
            spot,
            SharedString::from(field.text.clone()),
            runs,
            Self::colors(t),
            self.painted.clone(),
        )
        .selection(sel, empty_selected)
        .caret(caret, self.caret_bounds.clone())
        .code_spans(code)
        .found(found)
    }

    fn highlight(
        &self,
        lang: &str,
        code: &str,
        cx: &App,
    ) -> Vec<(Range<usize>, gpui::HighlightStyle)> {
        let Some(lang) = crate::languages::resolve(lang, cx) else {
            return Vec::new();
        };
        if code.is_empty() {
            return Vec::new();
        }
        let lang = lang.as_str();
        let key = (lang.to_string(), code.to_string());
        if let Some(hit) = self.highlights.borrow().get(&key) {
            return hit.clone();
        }
        let theme = gpui_component::Theme::global(cx).highlight_theme.clone();
        let styles = HIGHLIGHTERS.with_borrow_mut(|pool| {
            // Building a highlighter compiles the language's queries, which takes about 150 ms
            // for TypeScript in a debug build, so each language's highlighter is built once and
            // then given each block's code as a replacement of its whole text.
            let highlighter = pool
                .entry(lang.to_string())
                .or_insert_with(|| SyntaxHighlighter::new(lang));
            let rope = Rope::from(code);
            highlighter.update(Some(replace_all(highlighter.text(), &rope)), &rope, None);
            highlighter.styles(&(0..code.len()), &*theme)
        });
        let mut cache = self.highlights.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, styles.clone());
        styles
    }

    fn render_block(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::tokens(cx).clone();
        let Some(block) = self.doc.blocks.get(ix).cloned() else {
            return div().into_any_element();
        };
        let focused = self.focus.is_focused(window);
        let prose = t.prose_size;
        let prose_line = t.prose_line_height;
        let base = font(t.ui_font.clone());
        let scale = |f: f32| prose * (f / 15.);
        let content: AnyElement = match &block.kind {
            Kind::Paragraph | Kind::Empty | Kind::Item { .. } | Kind::Heading(_) => {
                let (size, line, weight, color) = match block.kind {
                    Kind::Heading(1) => (scale(28.), scale(36.), FontWeight::SEMIBOLD, t.text),
                    Kind::Heading(2) => (scale(21.), scale(28.), FontWeight::SEMIBOLD, t.text),
                    Kind::Heading(3) => (scale(17.), scale(24.), FontWeight::SEMIBOLD, t.text),
                    Kind::Heading(4) => (prose, prose_line, FontWeight::SEMIBOLD, t.text),
                    Kind::Heading(5) => (scale(14.), prose_line, FontWeight::SEMIBOLD, t.text),
                    Kind::Heading(_) => (scale(13.), prose_line, FontWeight::SEMIBOLD, t.text_2),
                    _ => (prose, prose_line, FontWeight::NORMAL, t.text),
                };
                let done = matches!(
                    &block.kind,
                    Kind::Item {
                        task: Some((true, _)),
                        ..
                    }
                );
                let color = if done { t.text_2 } else { color };
                let mut f = base.clone();
                f.weight = weight;
                let spot = Spot {
                    block: ix,
                    field: 0,
                };
                let field = block.fields.first().cloned().unwrap_or_default();
                let runs = Self::runs(&field, &f, color, &t);
                let text = self.field_element(spot, &field, runs, focused, &t);
                let mut row = div()
                    .relative()
                    .w_full()
                    .text_size(size)
                    .line_height(line)
                    .child(text);
                if let Kind::Item {
                    ordered,
                    marker,
                    task,
                } = &block.kind
                {
                    row = row.pl(px(24.)).child(self.render_marker(
                        ix,
                        *ordered,
                        marker,
                        task.as_ref().map(|t| t.0),
                        line,
                        &t,
                        cx,
                    ));
                }
                row.into_any_element()
            }
            Kind::Code { .. } if self.is_diagram(ix) => {
                self.render_diagram(ix, &block, focused, &t, window, cx)
            }
            Kind::Code { fenced, lang } => {
                let code = self.render_code(ix, &block, *fenced, lang, focused, &t, cx);
                match self.unsupported_diagram(ix) {
                    Some(kind) => div()
                        .w_full()
                        .child(code)
                        .child(
                            div()
                                .pt(px(4.))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(t.text_2)
                                .child(format!(
                                    "Margin can't draw {kind} diagrams, so this shows the code."
                                )),
                        )
                        .into_any_element(),
                    None => code,
                }
            }
            Kind::Table { aligns, rows } => {
                self.render_table(ix, &block, aligns, rows, focused, &t, window, cx)
            }
            Kind::Rule => div()
                .w_full()
                .py(px(10.))
                .child(div().w_full().h(px(1.)).bg(t.border_strong))
                .into_any_element(),
            Kind::Image { src, alt } => self.render_image(ix, &block, src, alt, &t, window, cx),
            Kind::Raw { label } => {
                let spot = Spot {
                    block: ix,
                    field: 0,
                };
                let field = block.fields.first().cloned().unwrap_or_default();
                let mono = font(t.mono_font.clone());
                let runs = Self::runs(&field, &mono, t.text_2, &t);
                div()
                    .relative()
                    .w_full()
                    .rounded(px(6.))
                    .bg(t.fill)
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(t.code_size * 0.9)
                    .line_height(t.code_line_height)
                    .child(self.field_element(spot, &field, runs, focused, &t))
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .right(px(10.))
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .text_color(t.text_3)
                            .child(*label),
                    )
                    .into_any_element()
            }
        };
        // Quote bars, list indentation and spacing.
        let mut content = content;
        for _ in 0..block.quote {
            content = div()
                .w_full()
                .border_l(px(3.))
                .border_color(t.border_strong)
                .pl(px(14.))
                .child(content)
                .into_any_element();
        }
        let item_indent = match block.kind {
            Kind::Item { .. } => block.indent.saturating_sub(1),
            _ => block.indent,
        };
        let (pad_top, pad_bottom) = match block.kind {
            Kind::Heading(1) => (px(6.), px(4.)),
            Kind::Heading(2) => (px(14.), px(2.)),
            Kind::Heading(3) => (px(10.), px(0.)),
            Kind::Heading(_) => (px(8.), px(0.)),
            _ => (px(3.), px(3.)),
        };
        // The blank line that separates blocks is drawn as a gap of 12 px. An empty block after a
        // blank line takes that gap itself, so the caret on it is lower than on the empty line
        // before, and a paragraph that replaces the empty block does not move when text is typed.
        let previous = ix.checked_sub(1).and_then(|p| self.doc.blocks.get(p));
        let gap = match previous {
            Some(prev) if block.kind == Kind::Empty => {
                if prev.kind != Kind::Empty
                    && self.doc.line_of(block.range.start) > self.doc.line_of(prev.range.end) + 1
                {
                    px(12.)
                } else {
                    px(0.)
                }
            }
            Some(prev) if block.gap_before && prev.kind != Kind::Empty => px(12.),
            _ => px(0.),
        };
        let hovered = self.hovered == Some(ix);
        let label: SharedString = block
            .fields
            .first()
            .map(|f| f.text.chars().take(60).collect::<String>())
            .unwrap_or_else(|| "Block".into())
            .into();
        let accent = t.accent;
        let handles =
            (hovered && block.kind != Kind::Empty).then(|| self.render_handles(ix, label, &t, cx));
        let page_margin = page_column(self.list_width.as_f32()).0;
        div()
            .id(("md-block", ix))
            .w_full()
            .flex()
            .justify_center()
            .px(px((page_margin - 10.).max(0.)))
            .pt(gap)
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                if this.hovered != Some(ix) && !this.on_table_bar {
                    this.hovered = Some(ix);
                    cx.notify();
                }
            }))
            .drag_over::<DraggedBlock>(move |style, _, _, _| {
                style.border_t_2().border_color(accent)
            })
            .on_drop(
                cx.listener(move |this, dragged: &DraggedBlock, window, cx| {
                    this.drop_block(dragged.ix, ix, window, cx);
                }),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(PAGE_WIDTH + px(20.))
                    .px(px(10.))
                    .child(
                        div()
                            .relative()
                            .pl(px(24. * item_indent as f32))
                            .pt(pad_top)
                            .pb(pad_bottom)
                            .child(content)
                            .children(handles),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_marker(
        &self,
        ix: usize,
        ordered: bool,
        marker: &str,
        task: Option<bool>,
        line: Pixels,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(done) = task {
            let accent = t.accent;
            let border = t.text_3;
            return div()
                .id(("md-task", ix))
                .absolute()
                .left(px(1.))
                .top((line - px(14.)) / 2.)
                .size(px(14.))
                .rounded(px(4.))
                .border(px(1.5))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .when(done, |this| this.bg(accent).border_color(accent))
                .when(!done, |this| this.border_color(border))
                .when(done, |this| {
                    this.child(
                        div()
                            .text_size(px(10.))
                            .line_height(px(10.))
                            .text_color(gpui::white())
                            .font_weight(FontWeight::BOLD)
                            .child("✓"),
                    )
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.toggle_task(ix, window, cx);
                }))
                .into_any_element();
        }
        let left = if ordered { px(0.) } else { px(6.) };
        div()
            .absolute()
            .left(left)
            .top_0()
            .text_color(t.text_2)
            .child(marker.to_string())
            .into_any_element()
    }

    fn render_handles(
        &self,
        ix: usize,
        label: SharedString,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill = t.fill;
        let color = t.text_3;
        let button = |id: &'static str| {
            div()
                .id((id, ix))
                .w(px(22.))
                .h(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(color)
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
        };
        let dragged = DraggedBlock { ix, label };
        div()
            .absolute()
            .left(px(-52.))
            .top(px(3.))
            .flex()
            .gap(px(2.))
            .child(
                button("md-add")
                    .text_size(px(16.))
                    .child("+")
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Add a block below").build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.add_below(ix, window, cx);
                    })),
            )
            .child(
                button("md-drag")
                    .text_size(px(12.))
                    .child("⠿")
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Drag to move").build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_drag(dragged, |dragged, _: Point<Pixels>, _, cx| {
                        cx.new(|_| dragged.clone())
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_code(
        &self,
        ix: usize,
        block: &Block,
        fenced: bool,
        lang: &str,
        focused: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono = font(t.mono_font.clone());
        let code_ix = usize::from(fenced);
        let code = block.fields.get(code_ix).cloned().unwrap_or_default();
        let styles = self.highlight(lang, &code.text, cx);
        let runs = code_runs(&code.text, &styles, &mono, t.text);
        let code_el = self.field_element(
            Spot {
                block: ix,
                field: code_ix,
            },
            &code,
            runs,
            focused,
            t,
        );
        let info = fenced.then(|| {
            let field = block.fields.first().cloned().unwrap_or_default();
            let ui = font(t.ui_font.clone());
            let runs = Self::runs(&field, &ui, t.text_3, t);
            let spot = Spot {
                block: ix,
                field: 0,
            };
            let in_info = self.caret().is_some_and(|c| c.spot == spot);
            div()
                .absolute()
                .top(px(8.))
                .right(px(10.))
                .min_w(px(if in_info { 40. } else { 1. }))
                .text_size(px(11.))
                .line_height(px(14.))
                .text_color(t.text_3)
                .when(in_info, |this| {
                    this.border_b_1().border_color(t.border_strong)
                })
                .child(self.field_element(spot, &field, runs, focused, t))
        });
        div()
            .relative()
            .w_full()
            .rounded(px(8.))
            .bg(code_surface(t))
            .border_1()
            .border_color(t.border)
            .px(px(16.))
            .py(px(12.))
            .text_size(t.code_size * (12.5 / 14.))
            .line_height(t.code_line_height * (20. / 21.))
            .child(code_el)
            .children(info)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_image(
        &mut self,
        ix: usize,
        block: &Block,
        src: &str,
        alt: &str,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let caption = div()
            .debug_selector(|| "picture-caption".into())
            .mt(px(6.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(t.text_3)
            .child(src.to_string());
        let path = resolve_image(src, self.base_dir.as_deref());
        // A loading or failed picture is the alt text box, so both have the same height. A loaded
        // one has the explicit size it will be drawn at, which the list measures.
        let loaded = path.as_ref().and_then(|path| {
            let resource = gpui::Resource::Path(path.as_path().into());
            match window.use_asset::<gpui::ImgResourceLoader>(&resource, cx) {
                Some(Ok(image)) => Some(Some(image)),
                Some(Err(_)) => None,
                None => {
                    self.pending_pictures.insert(ix, path.clone());
                    Some(None)
                }
            }
        });
        if !matches!(loaded, Some(None)) {
            self.pending_pictures.remove(&ix);
        }
        let image: AnyElement = match (path, loaded) {
            (Some(path), Some(Some(data))) => {
                let size = data.size(0);
                let room = if self.list_width > px(0.) {
                    self.column_room(block)
                } else {
                    PAGE_WIDTH.as_f32()
                };
                let (w, h) = fit_image(
                    size.width.0 as f32,
                    size.height.0 as f32,
                    room,
                    IMAGE_MAX_HEIGHT,
                );
                let title = picture_title(src, alt);
                div()
                    .id(("md-picture", ix))
                    .debug_selector(|| "picture".into())
                    .w(px(w))
                    .h(px(h))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if plain_click(event) {
                            this.expand_image(ix, data.clone(), &title, window, cx);
                        }
                    }))
                    .child(img(path).w(px(w)).h(px(h)).rounded(px(6.)))
                    .into_any_element()
            }
            _ => div()
                .debug_selector(|| "picture-alt".into())
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(t.fill)
                .text_color(t.text_2)
                .child(if alt.is_empty() {
                    "Image".to_string()
                } else {
                    alt.to_string()
                })
                .into_any_element(),
        };
        div()
            .py(px(4.))
            .child(image)
            .child(caption)
            .into_any_element()
    }

    fn render_slash(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let slash = self.slash.as_ref()?;
        let caret = (*self.caret_bounds.borrow())?;
        // The menu lines up with the `/`, as typed.
        let anchor_x = self
            .doc
            .spot_for(slash.at, self.hint)
            .and_then(|spot| {
                let field = self.doc.field(spot)?;
                let painted = self.painted_for(spot)?;
                Some(painted.position_for(field.to_display(slash.at)).x)
            })
            .unwrap_or(caret.left());
        let query = self.slash_query().unwrap_or_default();
        let matches = slash.matches(&query);
        if matches.is_empty() {
            return None;
        }
        let selected = slash.selected.min(matches.len() - 1);
        let mut menu = div()
            .w(px(280.))
            .p(px(4.))
            .rounded(px(8.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .shadow(theme::popover_shadow(t))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text);
        for (row, &item) in matches.iter().enumerate() {
            let Some(entry) = slash.items.get(item) else {
                continue;
            };
            let (label, sign, icon) = (entry.label.clone(), entry.hint.clone(), entry.icon.clone());
            menu = menu.child(
                div()
                    .id(("slash", item))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .when(row == selected, |this| this.bg(t.selection))
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.bg_editor)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_2)
                            .child(icon),
                    )
                    .child(label)
                    .child(
                        div()
                            .ml_auto()
                            .font_family(t.mono_font.clone())
                            .text_size(px(11.))
                            .text_color(t.text_3)
                            .child(sign),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.choose_slash(item, window, cx);
                    })),
            );
        }
        menu = menu.child(
            div()
                .mt(px(4.))
                .mx(px(-4.))
                .mb(px(-4.))
                .px(px(12.))
                .py(px(6.))
                .border_t_1()
                .border_color(t.border)
                .flex()
                .gap(px(12.))
                .text_size(px(11.))
                .text_color(t.text_3)
                .child("↑↓ to choose")
                .child("↩ to insert")
                .child("esc to close"),
        );
        Some(
            deferred(
                anchored()
                    .position(point(anchor_x, caret.bottom() + px(6.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn render_bar(&self, t: &Tokens) -> Option<AnyElement> {
        let bar = self.bar.as_ref()?;
        let status = match &bar.kind {
            BarKind::Find { matches, current } => {
                if matches.is_empty() {
                    "No results".to_string()
                } else {
                    format!("{} of {}", current + 1, matches.len())
                }
            }
            BarKind::Link { .. } => "↩ to link".to_string(),
        };
        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(16.))
                .w(px(320.))
                .p(px(6.))
                .rounded(px(8.))
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_strong)
                .shadow(theme::popover_shadow(t))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .child(gpui_component::input::Input::new(&bar.input).small()),
                )
                .child(div().text_size(px(11.)).text_color(t.text_3).child(status))
                .into_any_element(),
        )
    }
}

/// Figure blocks (Plan T17).
impl BlocksView {
    /// The figure module a fence language names: one of the extension's modules of the figure
    /// world, called the same as the language.
    fn figure_for(&self, lang: &str) -> Option<std::sync::Arc<crate::component::figure::Figure>> {
        self.link.setup.as_ref()?.figure_for(lang)
    }

    /// The fence language of block `ix`, empty when it is not a fenced block.
    fn fence_lang(&self, ix: usize) -> String {
        match self.doc.blocks.get(ix).map(|b| &b.kind) {
            Some(Kind::Code { fenced: true, lang }) => lang.clone(),
            _ => String::new(),
        }
    }

    /// Whether block `ix` shows as a diagram: a fence naming a figure module, of a type the
    /// module draws, or the one whose source is open, whatever its text says now.
    fn is_diagram(&self, ix: usize) -> bool {
        let Some(block) = self.doc.blocks.get(ix) else {
            return false;
        };
        let Kind::Code { fenced: true, lang } = &block.kind else {
            return false;
        };
        if self.figure_for(lang).is_none() {
            return false;
        }
        self.diagram_open == Some(ix)
            || block
                .code_field()
                .and_then(|f| diagram::is_supported(&f.text))
                .unwrap_or(false)
    }

    /// The diagram type of a figure block that the diagram module does not draw.
    fn unsupported_diagram(&self, ix: usize) -> Option<String> {
        let block = self.doc.blocks.get(ix)?;
        let Kind::Code { fenced: true, lang } = &block.kind else {
            return None;
        };
        self.figure_for(lang)?;
        let code = &block.code_field()?.text;
        match diagram::is_supported(code) {
            Some(false) => diagram::diagram_type(code).map(str::to_string),
            _ => None,
        }
    }

    /// The diagram block holding source `offset` whose source is hidden.
    fn closed_diagram_at(&self, offset: usize) -> Option<usize> {
        let ix = self.doc.block_at(offset)?;
        let block = self.doc.blocks.get(ix)?;
        (offset <= block.range.end && self.diagram_open != Some(ix) && self.is_diagram(ix))
            .then_some(ix)
    }

    /// The source of the open diagram hides once the caret leaves its block. After an outside
    /// change the open block follows the caret.
    fn settle_diagram(&mut self) {
        if self.diagram_open.is_none() {
            return;
        }
        let head = self.head;
        let open = self.doc.block_at(head).filter(|&ix| {
            self.doc
                .blocks
                .get(ix)
                .is_some_and(|b| b.range.start <= head && head <= b.range.end)
        });
        let still = open.filter(|&ix| {
            self.diagram_open = Some(ix);
            self.is_diagram(ix)
        });
        self.diagram_open = still;
    }

    /// Selects block `ix` whole, as a click on its diagram does.
    fn select_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(range) = self.doc.blocks.get(ix).map(|b| b.range.clone()) else {
            return;
        };
        self.end_typing(cx);
        self.anchor = range.start;
        self.head = range.end;
        self.hint = None;
        self.goal_x = None;
        self.push_selection(cx);
        cx.notify();
    }

    /// The closed diagram block the selection is exactly.
    fn selected_diagram(&self) -> Option<usize> {
        let selection = self.selection();
        let ix = self.doc.block_at(selection.start)?;
        let block = self.doc.blocks.get(ix)?;
        (block.range == selection && self.diagram_open != Some(ix) && self.is_diagram(ix))
            .then_some(ix)
    }

    /// With a diagram selected, the arrow keys move to the field before or after it.
    fn leave_diagram(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.selected_diagram() else {
            return false;
        };
        let fields = self.doc.blocks.get(ix).map_or(0, |b| b.fields.len());
        let edge = Spot {
            block: ix,
            field: if back { 0 } else { fields.saturating_sub(1) },
        };
        if let Some(next) = self.doc.step(edge, back)
            && let Some(f) = self.doc.field(next)
        {
            let offset = if back { f.end() } else { f.start() };
            self.set_head(offset, Some(next), false, cx);
        }
        true
    }

    /// Shows the source of diagram `ix` below it, with the caret at its start.
    fn open_diagram(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self
            .doc
            .blocks
            .get(ix)
            .and_then(|b| b.code_field())
            .map(|f| f.start())
        else {
            return;
        };
        window.focus(&self.focus, cx);
        self.end_typing(cx);
        self.slash = None;
        self.diagram_open = Some(ix);
        self.goal_x = None;
        self.set_head(
            start,
            Some(Spot {
                block: ix,
                field: 1,
            }),
            false,
            cx,
        );
    }

    /// The expanded diagram's dialog.
    pub fn diagram_dialog(&self) -> Option<&Entity<DiagramDialog>> {
        self.dialog.as_ref().map(|(d, _)| d)
    }

    /// Expand: opens diagram `ix` in a large dialog with zoom and pan.
    pub fn expand_diagram(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let theme = theme::tokens(cx).clone();
        let key = diagram::Key {
            lang: self.fence_lang(ix),
            source: self
                .doc
                .blocks
                .get(ix)
                .and_then(|b| b.code_field())
                .map(|f| f.text.clone())
                .unwrap_or_default(),
            theme: diagram::DiagramTheme::from_tokens(&theme, code_surface(&theme)).key(),
        };
        let svg = match self.diagram_result(ix, cx) {
            Some(diagram::Outcome::Drawn(svg)) => Some((key, svg)),
            _ => self.diagram_last.get(&ix).cloned(),
        };
        let drawing = svg.and_then(|(key, svg)| self.diagram_with_pixels(&key, &svg, cx));
        let Some(drawing) = drawing else {
            self.expand_pending = Some(ix);
            return;
        };
        self.expand_pending = None;
        let title = self
            .doc
            .blocks
            .get(ix)
            .and_then(|b| b.code_field())
            .and_then(|f| diagram::diagram_type(&f.text))
            .map(diagram_title)
            .unwrap_or("Diagram");
        let dialog = cx.new(|cx| DiagramDialog::new(ix, drawing, title, cx));
        self.show_dialog(dialog, window, cx);
    }

    /// Expand a picture: opens the decoded `image` of block `ix` at its original pixel size in
    /// the same dialog, titled `title`. The dialog shares the page's pixels, so nothing is
    /// decoded again, and the caret and the text stay as they were.
    pub fn expand_image(
        &mut self,
        ix: usize,
        image: Arc<gpui::RenderImage>,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog =
            cx.new(|cx| DiagramDialog::new(ix, diagram::Diagram::picture(image), title, cx));
        self.show_dialog(dialog, window, cx);
    }

    /// Shows `dialog`, focused, and puts the focus back on the page when it closes.
    fn show_dialog(
        &mut self,
        dialog: Entity<DiagramDialog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.subscribe_in(
            &dialog,
            window,
            |this: &mut Self, _, event: &DiagramDialogEvent, window, cx| match event {
                DiagramDialogEvent::Close => {
                    this.dialog = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }
            },
        );
        window.focus(&dialog.focus_handle(cx), cx);
        self.dialog = Some((dialog, subscription));
        cx.notify();
    }

    /// Gives the open dialog the drawing for its block's current source and theme.
    fn refresh_dialog(&mut self, cx: &mut Context<Self>) {
        let Some((dialog, _)) = &self.dialog else {
            return;
        };
        let dialog = dialog.clone();
        let ix = dialog.read(cx).block;
        let Some(code) = self
            .doc
            .blocks
            .get(ix)
            .and_then(|b| b.code_field())
            .map(|f| f.text.clone())
        else {
            return;
        };
        let t = theme::tokens(cx).clone();
        let theme = diagram::DiagramTheme::from_tokens(&t, code_surface(&t));
        let key = diagram::Key {
            lang: self.fence_lang(ix),
            source: code,
            theme: theme.key(),
        };
        if let Some(diagram::Outcome::Drawn(svg)) =
            self.diagram_outcome(key.clone(), theme, false, cx)
            && let Some(d) = self.diagram_with_pixels(&key, &svg, cx)
        {
            dialog.update(cx, |dialog, cx| dialog.set_diagram(d, cx));
        }
    }

    /// `svg` with pixels for the dialog: a raster of the diagram at any width, or `None` while
    /// one draws.
    fn diagram_with_pixels(
        &mut self,
        key: &diagram::Key,
        svg: &diagram::Svg,
        cx: &mut Context<Self>,
    ) -> Option<diagram::Diagram> {
        let image = self.diagram_pixels(key, svg, svg.width, svg.height, cx)?;
        Some(svg.with_image(image))
    }

    /// The pixels for the diagram drawn `width` × `height` logical pixels big: the raster at
    /// that size, drawing it off the main thread if there is none. Meanwhile an older raster of
    /// the same diagram at another width stands in, scaled by the image element.
    fn diagram_pixels(
        &mut self,
        key: &diagram::Key,
        svg: &diagram::Svg,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let (w, h) = diagram::raster_size(width, height, self.scale);
        let raster = diagram::RasterKey {
            key: key.clone(),
            width: w,
        };
        if let Some(image) = self.rasters.get(&raster, self.frame) {
            return Some(image);
        }
        if self.rasters.begin(raster.clone()) {
            let renderer = cx.svg_renderer();
            let markup = svg.markup.clone();
            let work = cx.background_spawn(async move {
                let image = diagram::rasterize_at(&markup, w, h, &renderer);
                diagram::release_freed_memory_soon();
                image
            });
            cx.spawn(async move |this, cx| {
                let image = work.await;
                this.update(cx, |this, cx| {
                    match image {
                        Some(image) => this.rasters.finish(raster, image, this.frame),
                        None => this.rasters.forget(&raster),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        self.rasters.any_for(key, self.frame)
    }

    /// The block index of the `k`th diagram, counting from 0. For captures.
    pub fn nth_diagram_block(&self, k: usize) -> Option<usize> {
        (0..self.doc.blocks.len())
            .filter(|&ix| self.is_diagram(ix))
            .nth(k)
    }

    /// The height block `ix` had when last laid out. For tests.
    pub fn block_height(&self, ix: usize) -> Option<f32> {
        self.list
            .bounds_for_item(ix)
            .map(|b| b.size.height.as_f32())
    }

    /// How many drawn picture blocks still wait for their picture to load and be measured again.
    /// For tests.
    #[doc(hidden)]
    pub fn pending_pictures(&self) -> usize {
        self.pending_pictures.len()
    }

    /// The bounds block `ix` had when last laid out, in the list's own space. For tests.
    pub fn block_bounds(&self, ix: usize) -> Option<gpui::Bounds<Pixels>> {
        self.list.bounds_for_item(ix)
    }

    /// The block at the top of the list and how far it is scrolled. For tests.
    pub fn scroll_top(&self) -> (usize, Pixels) {
        let top = self.list.logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    }

    /// Scrolls so block `ix` starts `offset` above the top of the view. For tests.
    pub fn scroll_to_block(&mut self, ix: usize, offset: Pixels) {
        self.list.scroll_to(gpui::ListOffset {
            item_ix: ix,
            offset_in_item: offset,
        });
    }

    /// The SVG cache's entry count and its bytes. For tests.
    pub fn diagram_svg_entries(&self) -> (usize, usize) {
        (
            self.diagrams.len(),
            self.diagrams.bytes(diagram::Outcome::bytes),
        )
    }

    /// Drops every diagram raster, as evicting all of them does. For tests.
    pub fn clear_diagram_images(&mut self, cx: &mut Context<Self>) {
        self.rasters.clear();
        cx.notify();
    }

    /// How many blocks keep a last good drawing. For tests.
    pub fn diagram_last_len(&self) -> usize {
        self.diagram_last.len()
    }

    /// Weak references to the pixels of every diagram held. For tests.
    pub fn diagram_images(&self) -> Vec<std::sync::Weak<gpui::RenderImage>> {
        self.rasters.images()
    }

    /// The diagram cache's byte count and entry count, for the memory capture.
    pub fn diagram_cache_stats(&self) -> (usize, usize) {
        (
            self.diagrams.bytes(diagram::Outcome::bytes) + self.rasters.bytes(),
            self.diagrams.len() + self.rasters.len(),
        )
    }

    /// The diagram block whose code shows below it.
    pub fn open_diagram_block(&self) -> Option<usize> {
        self.diagram_open
    }

    /// What block `ix` drew for its current source in the current theme, if it is done.
    pub fn diagram_result(&self, ix: usize, cx: &App) -> Option<diagram::Outcome> {
        let code = self.doc.blocks.get(ix)?.code_field()?;
        let t = theme::tokens(cx);
        let key = diagram::Key {
            lang: self.fence_lang(ix),
            source: code.text.clone(),
            theme: diagram::DiagramTheme::from_tokens(t, code_surface(t)).key(),
        };
        match self.diagrams.get(&key)? {
            diagram::Slot::Done(outcome) => Some(outcome.clone()),
            diagram::Slot::Pending => None,
        }
    }

    /// The Code button: shows the source, or hides it and selects the diagram.
    pub fn toggle_diagram_code(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.diagram_open == Some(ix) {
            self.diagram_open = None;
            window.focus(&self.focus, cx);
            self.select_block(ix, cx);
        } else {
            self.open_diagram(ix, window, cx);
        }
    }

    fn click_diagram(
        &mut self,
        ix: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count >= 2 {
            self.expand_diagram(ix, window, cx);
            return;
        }
        window.focus(&self.focus, cx);
        self.slash = None;
        if self.diagram_open == Some(ix) {
            return;
        }
        self.diagram_open = None;
        self.select_block(ix, cx);
    }

    /// The rendered diagram for `key`, starting a render when there is none. `None` while one
    /// runs. Typing in the open diagram renders once it pauses for [`diagram::DEBOUNCE`].
    fn diagram_outcome(
        &mut self,
        key: diagram::Key,
        theme: diagram::DiagramTheme,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<diagram::Outcome> {
        match self.diagrams.get(&key) {
            Some(diagram::Slot::Done(outcome)) => return Some(outcome.clone()),
            Some(diagram::Slot::Pending) => return None,
            None => {}
        }
        if !open {
            self.start_diagram(key, theme, cx);
            return None;
        }
        if self.diagram_wait.as_ref().is_some_and(|(k, _)| *k == key) {
            return None;
        }
        let waiting = key.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(diagram::DEBOUNCE).await;
            this.update(cx, |this, cx| this.start_diagram(waiting, theme, cx))
                .ok();
        });
        self.diagram_wait = Some((key, task));
        None
    }

    /// Renders a diagram off the main thread and stores it in the cache.
    fn start_diagram(
        &mut self,
        key: diagram::Key,
        theme: diagram::DiagramTheme,
        cx: &mut Context<Self>,
    ) {
        if !self.diagrams.begin(key.clone()) {
            return;
        }
        let svg = cx.svg_renderer();
        let source = key.source.clone();
        let figure = self.figure_for(&key.lang);
        let work = cx.background_spawn(async move {
            let started = std::time::Instant::now();
            let outcome = match &figure {
                Some(figure) => diagram::render(figure, &source, &theme, &svg),
                None => diagram::Outcome::Error("The diagram renderer is not available.".into()),
            };
            diagram::release_freed_memory_soon();
            log::info!(
                "blocks: rendered a {} diagram in {:.1} ms",
                diagram::diagram_type(&source).unwrap_or("empty"),
                started.elapsed().as_secs_f64() * 1000.
            );
            outcome
        });
        let limit = cx
            .background_executor()
            // The render has its own deadline once it starts. This only covers a long queue.
            .timer(diagram::DEADLINE * 12);
        cx.spawn(async move |this, cx| {
            let outcome = match futures::future::select(work, limit).await {
                futures::future::Either::Left((outcome, _)) => outcome,
                futures::future::Either::Right(_) => diagram::Outcome::TooSlow,
            };
            this.update(cx, |this, cx| {
                this.diagrams.finish(key, outcome);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The width a block's pictures and tables can use: the page's text column less the
    /// block's inset. The list's own bounds are borrowed while it lays out its items, so the
    /// width is the one of the last layout, and the column's own width before the first.
    pub(super) fn column_room(&self, block: &Block) -> f32 {
        let column = if self.list_width > px(0.) {
            page_column(self.list_width.as_f32()).1
        } else {
            PAGE_WIDTH.as_f32()
        };
        block_room(column, block.indent, block.quote)
    }

    fn render_diagram(
        &mut self,
        ix: usize,
        block: &Block,
        focused: bool,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        let code = block.fields.get(1).cloned().unwrap_or_default();
        let theme = diagram::DiagramTheme::from_tokens(t, code_surface(t));
        let open = self.diagram_open == Some(ix);
        let key = diagram::Key {
            lang: self.fence_lang(ix),
            source: code.text.clone(),
            theme: theme.key(),
        };
        let outcome = self.diagram_outcome(key.clone(), theme, open, cx);
        let last = self.diagram_last.get(&ix).cloned();
        let (drawing, message) = match outcome {
            Some(diagram::Outcome::Drawn(d)) => {
                self.diagram_last.insert(ix, (key.clone(), d.clone()));
                (Some((key, d)), None)
            }
            Some(diagram::Outcome::Error(message)) => (last, Some(message)),
            Some(diagram::Outcome::Unsupported(kind)) => {
                (last, Some(format!("Margin can't draw {kind} diagrams.")))
            }
            Some(diagram::Outcome::TooSlow) => (
                last,
                Some(format!(
                    "This diagram took longer than {} seconds to draw.",
                    diagram::DEADLINE.as_secs()
                )),
            ),
            None => (last, None),
        };

        // Scaled down to the column, never up.
        let room = self.column_room(block);
        let selection = self.selection();
        let selected = !open
            && !selection.is_empty()
            && selection.start < block.range.end.max(block.range.start + 1)
            && selection.end > block.range.start;
        let picture = match drawing {
            Some((key, d)) => {
                // The block's size comes from the SVG alone, so it is the same with or without
                // its pixels.
                let (w, h) = displayed_size(d.width, d.height, room);
                let image = self.diagram_pixels(&key, &d, w, h, cx);
                div()
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .children(image.map(|image| img(image).w(px(w)).h(px(h))))
                    .when(selected, |this| {
                        this.child(div().absolute().inset_0().rounded(px(4.)).bg(t.selection))
                    })
                    .into_any_element()
            }
            None => div()
                .h(px(48.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .text_color(t.text_3)
                .when(selected, |this| this.bg(t.selection).rounded(px(4.)))
                .child(if message.is_some() {
                    "No diagram yet"
                } else {
                    "Drawing the diagram…"
                })
                .into_any_element(),
        };
        let picture = div()
            .id(("md-diagram", ix))
            .w_full()
            .pt(px(14.))
            .flex()
            .justify_center()
            .cursor_default()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.click_diagram(ix, event, window, cx);
                }),
            )
            .child(picture);
        let message = message.map(|m| {
            div()
                .pt(px(8.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(t.text_2)
                .child(m)
        });

        // The label, editable as the fence's info string while the source shows, and Code.
        let label: AnyElement = if open {
            let field = block.fields.first().cloned().unwrap_or_default();
            let ui = font(t.ui_font.clone());
            let runs = Self::runs(&field, &ui, t.text_3, t);
            let spot = Spot {
                block: ix,
                field: 0,
            };
            div()
                .min_w(px(40.))
                .border_b_1()
                .border_color(t.border_strong)
                .child(self.field_element(spot, &field, runs, focused, t))
                .into_any_element()
        } else {
            div()
                .child(
                    block
                        .fields
                        .first()
                        .map(|f| f.text.clone())
                        .unwrap_or_default(),
                )
                .into_any_element()
        };
        let fill = t.fill;
        let code_button = div()
            .id(("md-diagram-code", ix))
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_color(t.text_2)
            .cursor_pointer()
            .when(open, |this| this.bg(t.fill_strong))
            .hover(move |s| s.bg(fill))
            .child(
                gpui::svg()
                    .path(crate::assets::SOURCE)
                    .size(px(13.))
                    .text_color(t.text_2),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(if open {
                    "Hide the code"
                } else {
                    "Edit the diagram's code"
                })
                .build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.toggle_diagram_code(ix, window, cx);
            }));
        let expand_button = div()
            .id(("md-diagram-expand", ix))
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_color(t.text_2)
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .child(
                gpui::svg()
                    .path(crate::assets::MAXIMIZE)
                    .size(px(13.))
                    .text_color(t.text_2),
            )
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("Open the diagram large, to zoom and pan")
                    .build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.expand_diagram(ix, window, cx);
            }));
        let header = div()
            .absolute()
            .top(px(6.))
            .right(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(t.text_3)
            .child(label)
            .child(code_button)
            .child(expand_button);

        let source = open.then(|| {
            let mono = font(t.mono_font.clone());
            let runs = code_runs(&code.text, &[], &mono, t.text);
            let spot = Spot {
                block: ix,
                field: 1,
            };
            div()
                .mt(px(12.))
                .pt(px(10.))
                .border_t_1()
                .border_color(t.border)
                .text_size(t.code_size * (12.5 / 14.))
                .line_height(t.code_line_height * (20. / 21.))
                .child(self.field_element(spot, &code, runs, focused, t))
        });
        div()
            .relative()
            .w_full()
            .rounded(px(8.))
            .bg(code_surface(t))
            .border_1()
            .border_color(if selected { t.accent } else { t.border })
            .px(px(16.))
            .py(px(12.))
            .child(picture)
            .children(message)
            .children(source)
            .child(header)
            .into_any_element()
    }
}

/// The size a diagram of `width` × `height` shows at in `room`: scaled down to fit, never up.
fn displayed_size(width: f32, height: f32, room: f32) -> (f32, f32) {
    let w = width.min(room);
    (w, height * w / width)
}

/// The width a block's pictures and tables can use inside a text column `column` wide: the
/// column less the block's list indent, quote bars and the 34 px a picture's frame takes.
fn block_room(column: f32, indent: usize, quote: usize) -> f32 {
    (column - (24. * indent as f32 + 17. * quote as f32 + 34.)).max(40.)
}

/// The distance from the pane's edge to the text, in logical pixels. It leaves room for the
/// block handles on the left and the table's add-column bar on the right.
const PAGE_MARGIN: f32 = 56.;

/// The side margin and the text width of the page in a pane `pane` pixels wide. The margin
/// is `PAGE_MARGIN`, shrinking down to 12 once the text would be under 320 px wide. The text
/// is at most `PAGE_WIDTH`.
fn page_column(pane: f32) -> (f32, f32) {
    if pane <= 0. {
        return (PAGE_MARGIN, PAGE_WIDTH.as_f32());
    }
    let margin = ((pane - 320.) / 2.).clamp(12., PAGE_MARGIN);
    let text = (pane - 2. * margin).clamp(0., PAGE_WIDTH.as_f32());
    (margin, text)
}

/// The dialog's title for a picture: its alt text, or the file's name when there is none.
fn picture_title(src: &str, alt: &str) -> String {
    if alt.is_empty() {
        src.rsplit('/').next().unwrap_or(src).to_string()
    } else {
        alt.to_string()
    }
}

/// Whether `event` is a plain left click: one press, no Shift, Ctrl, Alt or ⌘, released within a
/// few pixels of where it started. A drag or a Shift-click is a selection, not an opening.
fn plain_click(event: &ClickEvent) -> bool {
    let ClickEvent::Mouse(click) = event else {
        return false;
    };
    let moved = click.up.position - click.down.position;
    click.down.click_count == 1
        && event.standard_click()
        && !click.down.modifiers.modified()
        && !click.up.modifiers.modified()
        && moved.x.as_f32().abs() <= 4.
        && moved.y.as_f32().abs() <= 4.
}

/// The tallest a picture shows, in logical pixels.
const IMAGE_MAX_HEIGHT: f32 = 480.;

/// The size a `width` × `height` picture shows at within `max_w` × `max_h`: scaled down to fit
/// with its proportions kept, never up.
fn fit_image(width: f32, height: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    if width <= 0. || height <= 0. {
        return (0., 0.);
    }
    let scale = (max_w / width).min(max_h / height).min(1.);
    (width * scale, height * scale)
}

/// The dialog title for a diagram type keyword.
fn diagram_title(kind: &str) -> &'static str {
    match kind {
        "flowchart" | "flowchart-v2" | "graph" => "Flowchart",
        "sequenceDiagram" => "Sequence diagram",
        "classDiagram" | "classDiagram-v2" => "Class diagram",
        "stateDiagram" | "stateDiagram-v2" => "State diagram",
        "erDiagram" => "Entity relationship diagram",
        "gantt" => "Gantt chart",
        "pie" => "Pie chart",
        "mindmap" => "Mind map",
        "xychart" | "xychart-beta" => "Chart",
        "block" | "block-beta" => "Block diagram",
        "architecture" | "architecture-beta" => "Architecture diagram",
        k if k.starts_with("C4") => "C4 diagram",
        _ => "Diagram",
    }
}

/// The background of a code block, which a diagram sits on too.
pub fn code_surface(t: &Tokens) -> Hsla {
    if t.is_dark() {
        gpui::rgb(0x252527).into()
    } else {
        t.bg_panel
    }
}

fn styled_run(len: usize, style: Style, base: &gpui::Font, color: Hsla, t: &Tokens) -> TextRun {
    let mut f = base.clone();
    if style.bold {
        f.weight = FontWeight::BOLD;
    }
    if style.italic {
        f.style = FontStyle::Italic;
    }
    let mut color = color;
    if style.code {
        f = font(t.mono_font.clone());
        f.weight = base.weight;
    }
    if style.link {
        color = t.accent_text;
    }
    if style.quiet {
        color = t.text_2;
    }
    if style.strike {
        color = t.text_2;
    }
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: style.link.then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(t.accent_text.opacity(0.4)),
            wavy: false,
        }),
        strikethrough: style.strike.then(|| StrikethroughStyle {
            thickness: px(1.),
            color: Some(t.text_2),
        }),
    }
}

/// Runs for highlighted code: the highlighter's colours over the base mono font.
fn code_runs(
    text: &str,
    styles: &[(Range<usize>, gpui::HighlightStyle)],
    base: &gpui::Font,
    color: Hsla,
) -> Vec<TextRun> {
    let plain = |len: usize| TextRun {
        len,
        font: base.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut at = 0;
    for (range, style) in styles {
        let start = range.start.max(at).min(text.len());
        let end = range.end.min(text.len());
        if end <= start || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if start > at {
            runs.push(plain(start - at));
        }
        let mut f = base.clone();
        if let Some(w) = style.font_weight {
            f.weight = w;
        }
        if let Some(s) = style.font_style {
            f.style = s;
        }
        runs.push(TextRun {
            len: end - start,
            font: f,
            color: style.color.unwrap_or(color),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        at = end;
    }
    if at < text.len() {
        runs.push(plain(text.len() - at));
    }
    runs
}

/// An image path from the file, made absolute against the file's folder. Web addresses show
/// their alt text instead.
fn resolve_image(src: &str, base: Option<&Path>) -> Option<PathBuf> {
    if src.is_empty() || src.contains("://") {
        return None;
    }
    let path = PathBuf::from(src.strip_prefix("file://").unwrap_or(src));
    if path.is_absolute() {
        return Some(path);
    }
    base.map(|b| b.join(path))
}

/// `path` relative to `base` when it is inside it, else absolute.
pub fn relative_path(path: &Path, base: Option<&Path>) -> String {
    let rel = base.and_then(|b| path.strip_prefix(b).ok());
    let text = rel.unwrap_or(path).to_string_lossy().to_string();
    if text.contains(' ') {
        format!("<{text}>")
    } else {
        text
    }
}

impl Focusable for BlocksView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for BlocksView {
    fn drop(&mut self) {
        // The diagrams' pixels go with the view. The allocator gets the memory back a second
        // later, once the fields are gone.
        diagram::release_freed_memory_soon();
    }
}

impl Render for BlocksView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let entity = cx.entity();
        self.frame += 1;
        self.scale = window.scale_factor();
        let mut last = std::mem::take(&mut self.diagram_last);
        last.retain(|&ix, _| self.is_diagram(ix));
        self.diagram_last = last;
        let focus = self.focus.clone();
        // The slash menu places itself from the last frame's text, before that is cleared.
        let slash = self.render_slash(&t, cx);
        let bar = self.render_bar(&t);
        self.painted.borrow_mut().clear();
        let first_frame = self.created.take();
        let width = self.list.viewport_bounds().size.width;
        if width != self.list_width {
            // The rows used the width of the last layout. Draw once more with the new one, or a
            // resize that ends here leaves the column at the old width until the next event.
            self.list_width = width;
            cx.notify();
        }
        if let Some(ix) = self.expand_pending
            && matches!(
                self.diagram_result(ix, cx),
                Some(diagram::Outcome::Drawn(_))
            )
        {
            self.expand_diagram(ix, window, cx);
        }
        self.refresh_dialog(cx);
        let dialog = self.dialog.as_ref().map(|(d, _)| {
            deferred(anchored().position(point(px(0.), px(0.))).child(d.clone())).with_priority(3)
        });
        if self.list.item_count() != self.doc.blocks.len() {
            self.list.reset(self.doc.blocks.len());
            self.pending_pictures.clear();
        }
        // The list keeps the height it measured for a picture's block, so a picture that has
        // loaded since needs its block measured again. Only the blocks drawn while loading are
        // looked at, not every block.
        let count = self.doc.blocks.len();
        self.pending_pictures.retain(|&ix, path| {
            if ix >= count {
                return false;
            }
            let resource = gpui::Resource::Path(path.as_path().into());
            if window
                .get_asset::<gpui::ImgResourceLoader>(&resource, cx)
                .is_some()
            {
                self.list.remeasure_items(ix..ix + 1);
                false
            } else {
                true
            }
        });
        div()
            .id("blocks-view")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(t.bg_editor)
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .cursor_text()
            .on_action(
                cx.listener(|this, _: &Left, _, cx| this.move_horizontal(true, false, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &Right, _, cx| this.move_horizontal(false, false, false, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                this.move_horizontal(true, true, false, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
                this.move_horizontal(false, true, false, cx)
            }))
            .on_action(
                cx.listener(|this, _: &WordLeft, _, cx| {
                    this.move_horizontal(true, false, true, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &WordRight, _, cx| {
                this.move_horizontal(false, false, true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.move_horizontal(true, true, true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.move_horizontal(false, true, true, cx)
            }))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.move_vertical(true, false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.move_vertical(false, false, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_vertical(true, true, cx)))
            .on_action(
                cx.listener(|this, _: &SelectDown, _, cx| this.move_vertical(false, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &LineStart, _, cx| this.move_line_edge(false, false, cx)),
            )
            .on_action(cx.listener(|this, _: &LineEnd, _, cx| this.move_line_edge(true, false, cx)))
            .on_action(
                cx.listener(|this, _: &SelectLineStart, _, cx| {
                    this.move_line_edge(false, true, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SelectLineEnd, _, cx| this.move_line_edge(true, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DocStart, _, cx| this.move_doc_edge(false, false, cx)),
            )
            .on_action(cx.listener(|this, _: &DocEnd, _, cx| this.move_doc_edge(true, false, cx)))
            .on_action(
                cx.listener(|this, _: &SelectDocStart, _, cx| this.move_doc_edge(false, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectDocEnd, _, cx| this.move_doc_edge(true, true, cx)),
            )
            .on_action(cx.listener(|this, _: &Newline, window, cx| this.newline(window, cx)))
            .on_action(cx.listener(|this, _: &Backspace, window, cx| this.backspace(window, cx)))
            .on_action(
                cx.listener(|this, _: &DeleteWordBack, window, cx| {
                    this.delete_word_back(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Delete, window, cx| this.delete_forward(window, cx)))
            .on_action(
                cx.listener(|this, _: &input::Delete, window, cx| this.delete_forward(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Indent, window, cx| this.tab(false, window, cx)))
            .on_action(cx.listener(|this, _: &Outdent, window, cx| this.tab(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &Bold, window, cx| {
                    this.format(WrapKind::Bold, "", window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Italic, window, cx| {
                this.format(WrapKind::Italic, "", window, cx)
            }))
            .on_action(cx.listener(|this, _: &InlineCode, window, cx| {
                this.format(WrapKind::Code, "", window, cx)
            }))
            .on_action(cx.listener(|this, _: &Strike, window, cx| {
                this.format(WrapKind::Strike, "", window, cx)
            }))
            .on_action(cx.listener(|this, _: &Link, window, cx| this.link(window, cx)))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(
                cx.listener(|this, _: &input::Undo, window, cx| this.undo(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &input::Redo, window, cx| this.undo(true, window, cx)))
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &input::Cut, window, cx| {
                this.copy(cx);
                let selection = this.selection();
                if !selection.is_empty() {
                    this.submit(Intent::Backspace, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &input::Paste, window, cx| this.paste(false, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::menus::PasteAndMatchStyle, window, cx| {
                    this.paste(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| this.select_all(cx)))
            .on_action(
                cx.listener(|this, _: &input::MoveToEnd, _, cx| {
                    this.move_doc_edge(true, false, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &input::MoveToStart, _, cx| {
                this.move_doc_edge(false, false, cx)
            }))
            .on_action(cx.listener(|this, _: &input::Search, window, cx| {
                let selected = this.doc.src[this.selection()].to_string();
                let value = if selected.contains('\n') {
                    String::new()
                } else {
                    selected
                };
                this.open_bar(
                    BarKind::Find {
                        matches: Vec::new(),
                        current: 0,
                    },
                    "Find",
                    &value,
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &crate::menus::FindNext, _, cx| {
                this.find_step(false, true, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::menus::FindPrevious, _, cx| {
                this.find_step(true, true, cx)
            }))
            .map(|this| table_ui::on_actions(this, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered && !this.on_table_bar && this.hovered.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.render_block(ix, window, cx)),
                )
                .size_full()
                .pt(px(28.))
                .pb(px(120.)),
            )
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, cx| {
                        if let Some(created) = first_frame {
                            log::info!(
                                "blocks: first frame {:.1} ms after the view was made",
                                created.elapsed().as_secs_f64() * 1000.
                            );
                        }
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(bar)
            .children(slash)
            .children(dialog)
    }
}

impl EntityInputHandler for BlocksView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = utf16_to_bytes(&self.doc.src, range);
        *adjusted = Some(bytes_to_utf16(&self.doc.src, range.clone()));
        self.doc.src.get(range).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: bytes_to_utf16(&self.doc.src, self.selection()),
            reversed: self.head < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .clone()
            .map(|r| bytes_to_utf16(&self.doc.src, r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| utf16_to_bytes(&self.doc.src, r))
            .or_else(|| self.marked.clone());
        if let Some(range) = range {
            self.anchor = range.start;
            self.head = range.end;
        }
        self.marked = None;
        if text.is_empty() && self.anchor == self.head {
            return;
        }
        self.type_text(text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| utf16_to_bytes(&self.doc.src, r))
            .or_else(|| self.marked.clone());
        if let Some(range) = range {
            self.anchor = range.start;
            self.head = range.end;
        }
        let start = self.selection().start;
        // A composition's steps are one undo step with the typing around them.
        if !self.typing {
            self.typing = true;
            self.state.update(cx, |state, _| state.begin_undo_group());
        }
        if !text.is_empty() || self.anchor != self.head {
            let edit = edit::Edit {
                changes: vec![edit::Change {
                    range: self.selection(),
                    text: text.to_string(),
                }],
                caret: start + text.len(),
                select_back: 0,
            };
            self.apply(edit, window, cx);
        }
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        *self.caret_bounds.borrow()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (spot, at) = self.hit(point)?;
        let offset = self.doc.field(spot)?.to_source(at);
        Some(bytes_to_utf16(&self.doc.src, offset..offset).start)
    }
}

fn utf16_to_bytes(text: &str, range: Range<usize>) -> Range<usize> {
    let mut utf16 = 0;
    let mut start = text.len();
    let mut end = text.len();
    for (ix, ch) in text.char_indices() {
        if utf16 == range.start {
            start = ix;
        }
        if utf16 == range.end {
            end = ix;
            break;
        }
        utf16 += ch.len_utf16();
    }
    start.min(end)..end
}

fn bytes_to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let count = |end: usize| {
        text.get(..end.min(text.len()))
            .map_or(0, |s| s.chars().map(char::len_utf16).sum())
    };
    count(range.start)..count(range.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_and_diagrams_get_the_page_column_less_their_inset() {
        assert_eq!(block_room(1024., 0, 0), 990.);
        assert_eq!(block_room(1024., 1, 1), 949.);
        assert_eq!(block_room(320., 0, 0), 286.);
        assert_eq!(block_room(30., 0, 0), 40.);
    }

    #[test]
    fn the_page_column_keeps_its_margin_and_shrinks_it_only_in_narrow_panes() {
        let cases = [
            (1400., 56., 1024.),
            (1136., 56., 1024.),
            (800., 56., 688.),
            (432., 56., 320.),
            (400., 40., 320.),
            (360., 20., 320.),
            (200., 12., 176.),
        ];
        for (pane, margin, text) in cases {
            let (m, w) = page_column(pane);
            assert_eq!((m, w), (margin, text), "pane {pane}");
            assert!(w >= 320f32.min(pane - 24.), "pane {pane}");
        }
    }

    #[test]
    fn a_picture_fits_its_box_with_its_proportions_and_never_grows() {
        assert_eq!(fit_image(300., 100., 680., 480.), (300., 100.));
        let (w, h) = fit_image(540., 900., 680., 480.);
        assert!((w - 288.).abs() < 0.01 && (h - 480.).abs() < 0.01);
        assert_eq!(fit_image(1360., 480., 680., 480.), (680., 240.));
        let (w, h) = fit_image(540., 900., 100., 480.);
        assert!((w - 100.).abs() < 0.01 && (h - 166.67).abs() < 0.01);
        assert_eq!(fit_image(0., 0., 680., 480.), (0., 0.));
    }

    #[test]
    fn a_diagram_block_is_as_tall_with_or_without_its_pixels() {
        // The block's size comes from the SVG's size and the room, never from an image, so
        // dropping a raster and drawing it again moves nothing below it.
        assert_eq!(displayed_size(300., 100., 700.), (300., 100.));
        assert_eq!(displayed_size(900., 300., 450.), (450., 150.));
        let (w, h) = displayed_size(517., 1900., 400.);
        assert_eq!(w, 400.);
        assert!((h - 1470.01).abs() < 0.1);
    }

    #[test]
    fn utf16_round_trip() {
        let text = "aé😀b";
        assert_eq!(bytes_to_utf16(text, 0..text.len()), 0..5);
        assert_eq!(utf16_to_bytes(text, 2..4), 3..7);
    }
}

thread_local! {
    /// One syntax highlighter per language, shared by every blocks tab (see `highlight`).
    static HIGHLIGHTERS: RefCell<HashMap<String, SyntaxHighlighter>> = RefCell::default();
}

/// The tree-sitter edit that replaces all of `old` with `new`.
pub(crate) fn replace_all(old: &Rope, new: &Rope) -> tree_sitter::InputEdit {
    let end = |text: &Rope| {
        let text = text.to_string();
        let row = text.matches('\n').count();
        let column = text.len() - text.rfind('\n').map_or(0, |i| i + 1);
        tree_sitter::Point::new(row, column)
    };
    tree_sitter::InputEdit {
        start_byte: 0,
        old_end_byte: old.len(),
        new_end_byte: new.len(),
        start_position: tree_sitter::Point::new(0, 0),
        old_end_position: end(old),
        new_end_position: end(new),
    }
}
