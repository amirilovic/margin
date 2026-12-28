//! The view's link to the extension that knows the document's format.
//!
//! The view keeps the text and draws the blocks. Everything the person does goes through
//! [`BlocksView::submit`]: the view applies a default edit at once, draws it, and sends the
//! action to the tab's worker. The worker answers on its own thread. An answer is applied only
//! when the text is still at the version it was made for, in the same undo step as the default.
//! Nothing here calls the guest.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{Context, Task, Window};

use super::{BlocksView, BlocksViewEvent};
use crate::component::blocks::{self, BlocksGuest, Change, Env, Item, Step, wit};
use crate::component::{Deadlines, Runtime, Update, Worker};
use crate::editors::blocks::doc::{Doc, Kind, Spot, WrapKind};
use crate::editors::blocks::edit::{self, Edit};

/// What the view needs to start a guest.
#[derive(Clone)]
pub struct BlocksEnv {
    pub runtime: Arc<Runtime>,
    pub env: Env,
    pub memory_mb: Option<u32>,
    /// Typed characters that end the typing run's undo step before they apply, from the
    /// manifest.
    pub breaks: String,
    /// The extension's modules of the figure world, by module name. A fence whose language is
    /// the name of one draws through it.
    pub figures: Vec<(String, Arc<crate::component::figure::Figure>)>,
}

impl BlocksEnv {
    /// The figure module a fence language names, in any case.
    pub fn figure_for(&self, lang: &str) -> Option<Arc<crate::component::figure::Figure>> {
        self.figures
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(lang))
            .map(|(_, f)| f.clone())
    }

    /// What starts the guest of the component editor `editor`, which has a module.
    pub fn from_editor(editor: &crate::extensions::manifest::FileEditor) -> Option<Self> {
        let spec = editor.component.as_ref()?;
        let runtime = crate::component::shared()?;
        // `<extensions folder>/<id>/<version>`, as `Runtime::load` keys its cache.
        let version = editor
            .folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let figures = figure_modules(editor, &runtime);
        Some(Self {
            runtime,
            env: Env {
                id: editor.extension.clone(),
                version,
                module: editor.folder.join(&spec.module),
            },
            memory_mb: spec.memory_mb,
            breaks: spec.breaks.clone(),
            figures,
        })
    }
}

/// The figure modules of the component editor `editor`, by module name, each shared with every
/// other user of the same module (a blocks tab, an export). Empty for an editor with no
/// component.
pub fn figure_modules(
    editor: &crate::extensions::manifest::FileEditor,
    runtime: &Arc<Runtime>,
) -> Vec<(String, Arc<crate::component::figure::Figure>)> {
    let Some(spec) = editor.component.as_ref() else {
        return Vec::new();
    };
    // `<extensions folder>/<id>/<version>`, as `Runtime::load` keys its cache.
    let version = editor
        .folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    spec.modules
        .iter()
        .filter(|(_, m)| m.world.starts_with("margin:ext/figure@"))
        .map(|(name, m)| {
            let figure = shared_figure(
                runtime,
                &editor.extension,
                &version,
                editor.folder.join(&m.module),
                spec.memory_mb,
            );
            (name.clone(), figure)
        })
        .collect()
}

/// The renderer for one extension, version and module path, shared by every tab through a weak
/// reference, so a second tab does not load a 22 MB figure module again. It goes when the
/// last tab using it closes.
fn shared_figure(
    runtime: &Arc<Runtime>,
    id: &str,
    version: &str,
    module: std::path::PathBuf,
    memory_mb: Option<u32>,
) -> Arc<crate::component::figure::Figure> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, Weak};
    type Key = (String, String, std::path::PathBuf);
    static FIGURES: OnceLock<Mutex<HashMap<Key, Weak<crate::component::figure::Figure>>>> =
        OnceLock::new();
    let map = FIGURES.get_or_init(Mutex::default);
    let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, weak| weak.strong_count() > 0);
    let key = (id.to_string(), version.to_string(), module.clone());
    if let Some(figure) = map.get(&key).and_then(Weak::upgrade) {
        return figure;
    }
    let figure = Arc::new(crate::component::figure::Figure::new(
        runtime.clone(),
        id.to_string(),
        version.to_string(),
        module,
        memory_mb,
    ));
    map.insert(key, Arc::downgrade(&figure));
    figure
}

/// What the person asked for, before it is an action for the guest.
#[derive(Clone, Debug)]
pub(super) enum Intent {
    Typed(String),
    Enter,
    Backspace,
    Delete,
    DeleteWord,
    Tab(bool),
    Wrap(WrapKind, String),
    ToggleTask(usize),
    MoveBlock {
        source: usize,
        target: usize,
        after: bool,
    },
    Table {
        at: usize,
        op: wit::TableOp,
        row: usize,
        column: usize,
    },
    InsertAfter(usize),
    Paste {
        match_style: bool,
    },
    Choose {
        id: String,
        anchor: usize,
        caret: usize,
        file: Option<String>,
    },
}

/// The menu the guest described: its items, and which one the arrow keys are on.
#[derive(Clone)]
pub(super) struct Slash {
    /// Source offset of the `/`.
    pub at: usize,
    pub selected: usize,
    pub items: Vec<wit::PopoverItem>,
}

impl Slash {
    /// The items matching `query`, as indexes into [`Self::items`].
    pub fn matches(&self, query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                q.is_empty()
                    || item.label.to_lowercase().contains(&q)
                    || item.keywords.iter().any(|k| k.starts_with(&q))
            })
            .map(|(ix, _)| ix)
            .collect()
    }
}

#[derive(Default)]
pub(super) struct GuestLink {
    pub setup: Option<BlocksEnv>,
    worker: Option<Worker<BlocksGuest>>,
    /// Counts the text changes and inputs the view made. An answer for an older number is stale.
    pub version: u64,
    /// The text changes the guest has not answered yet, to bring its blocks up to date.
    log: VecDeque<(u64, Range<usize>, String)>,
    /// What the person did while a command waited for its answer.
    held: VecDeque<Intent>,
    /// A change did not fit the blocks, or the source it was meant for. The next chance with a
    /// window reads the document again (see `recover`).
    pub(super) misfit: bool,
    /// Counts the guests started, so a caller can tell that one started while it worked.
    epoch: u64,
    /// The version of the command the view waits for.
    in_flight: Option<u64>,
    pub stopped: Option<String>,
    /// The guest answered once: the blocks are the document's.
    pub opened: bool,
    /// What undo does right after the typing at `.0`.
    undo_hint: Option<(u64, wit::EditResult)>,
    /// The answers the view applied, newest last, for tests.
    pub applied: Vec<u64>,
    _updates: Option<Task<()>>,
}

impl GuestLink {
    /// Every change was answered and no command or held input is left.
    pub fn is_idle(&self) -> bool {
        self.log.is_empty() && self.in_flight.is_none() && self.held.is_empty()
    }
}

/// The smallest replacement that turns `old` into `new`.
fn diff(old: &str, new: &str) -> (Range<usize>, String) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !(old.is_char_boundary(prefix) && new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let max = a.len().min(b.len()) - prefix;
    let mut suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max)
        .take_while(|(x, y)| x == y)
        .count();
    while !(old.is_char_boundary(a.len() - suffix) && new.is_char_boundary(b.len() - suffix)) {
        suffix -= 1;
    }
    (
        prefix..a.len() - suffix,
        new[prefix..b.len() - suffix].to_string(),
    )
}

fn wit_wrap(kind: WrapKind) -> wit::WrapKind {
    match kind {
        WrapKind::Bold => wit::WrapKind::Bold,
        WrapKind::Italic => wit::WrapKind::Italic,
        WrapKind::Strike => wit::WrapKind::Strike,
        WrapKind::Code => wit::WrapKind::Code,
        WrapKind::Link => wit::WrapKind::Link,
        WrapKind::Image => wit::WrapKind::Image,
    }
}

impl BlocksView {
    /// Starts the guest on the text as it is. Without an extension the view only draws and
    /// moves; the text editor shows the source instead.
    pub fn start_guest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.link.setup.clone() else {
            return;
        };
        let (tx, mut rx) = unbounded();
        self.link.stopped = None;
        self.link.held.clear();
        self.link.in_flight = None;
        self.link.log.clear();
        self.link.undo_hint = None;
        self.link.opened = false;
        self.link.epoch += 1;
        self.link.version += 1;
        let text = self.doc.src.clone();
        self.link.worker = Some(Worker::spawn(
            setup.runtime,
            setup.env,
            text,
            self.link.version,
            setup.memory_mb,
            Deadlines::default(),
            tx,
        ));
        self.link._updates = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(update) = rx.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_update(update, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Swaps the guest for one made from `setup`, keeping the text, the selection and the undo
    /// history, which the view holds.
    pub fn set_guest(&mut self, setup: BlocksEnv, window: &mut Window, cx: &mut Context<Self>) {
        self.link.setup = Some(setup);
        self.link.worker = None;
        // Another version may draw a diagram differently.
        self.diagrams = super::diagram::Cache::new(64);
        self.rasters = super::diagram::Rasters::new(super::diagram::RASTER_CAP);
        self.start_guest(window, cx);
    }

    /// The version of the extension the guest runs from, if it has one.
    pub fn guest_version(&self) -> Option<&str> {
        self.link.setup.as_ref().map(|s| s.env.version.as_str())
    }

    /// Starts the guest again after it stopped.
    pub fn restart_guest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_guest(window, cx);
        cx.notify();
    }

    /// Why the guest stopped, if it did.
    pub fn stopped(&self) -> Option<&str> {
        self.link.stopped.as_deref()
    }

    /// The text changed under the guest: tell it, and bring the blocks to the new text as far as
    /// the view can without parsing.
    pub(super) fn local_change(&mut self, range: Range<usize>, text: &str, notify: bool) -> u64 {
        self.link.version += 1;
        let version = self.link.version;
        self.generation += 1;
        if !self.doc.patch(range.clone(), text) {
            self.link.misfit = true;
        }
        if self.link.worker.is_some() {
            self.link
                .log
                .push_back((version, range.clone(), text.to_string()));
            if notify && let Some(worker) = &self.link.worker {
                worker.send(
                    version,
                    Item {
                        version,
                        change: Change::Edit {
                            range,
                            text: text.to_string(),
                        },
                    },
                );
            }
        }
        version
    }

    /// The text differs from the view's: an undo, a reload, the agent. One change tells the
    /// guest.
    pub(super) fn outside_change(&mut self, text: &str) {
        let (range, with) = diff(&self.doc.src, text);
        self.local_change(range, &with, true);
        if self.doc.src != text {
            self.doc = Doc::from_parts(text, Vec::new());
            self.link.misfit = true;
        }
    }

    /// The blocks or the source did not follow a change. The editor's text is the truth: the
    /// document is made of it again, a new guest instance reads it, and what was typed while a
    /// command waited goes in as plain edits, so no key is lost.
    pub(super) fn recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link.misfit = false;
        let text = self.state.read(cx).text().to_string();
        log::warn!(
            "the blocks view's blocks do not fit its text ({} bytes in the view, {} in the editor); reading again",
            self.doc.src.len(),
            text.len()
        );
        if text != self.doc.src {
            self.doc = Doc::from_parts(&text, Vec::new());
        }
        let in_bounds = |at: usize| {
            let mut at = at.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        self.anchor = in_bounds(self.anchor);
        self.head = in_bounds(self.head);
        self.marked = None;
        self.end_typing(cx);
        let held = std::mem::take(&mut self.link.held);
        self.start_guest(window, cx);
        self.list.reset(self.doc.blocks.len());
        for intent in held {
            if let Intent::Typed(text) = intent {
                let at = self.selection();
                self.end_typing(cx);
                self.default_edit(at, &text, true, window, cx);
            }
        }
        cx.notify();
    }

    fn selection_for_guest(&self) -> wit::Selection {
        let hint = self
            .doc
            .spot_for(self.head, self.hint)
            .and_then(|s| self.doc.field(s))
            .map(|f| wit::Hint {
                field_start: f.start() as u32,
            });
        wit::Selection {
            anchor: self.anchor as u32,
            head: self.head as u32,
            hint,
        }
    }

    /// Does what the person asked: a default edit now where there is one, and the guest's
    /// answer when it comes. What arrives while a command waits for its answer waits too, in
    /// order.
    pub(super) fn submit(&mut self, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        if self.link.setup.is_some() && self.link.worker.is_none() {
            // The guest stopped: the text is safe and the tab shows the source.
            return;
        }
        if self.link.in_flight.is_some() {
            self.link.held.push_back(intent);
            return;
        }
        self.run(intent, window, cx);
    }

    fn run(&mut self, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        if self.link.misfit {
            self.recover(window, cx);
        }
        let epoch = self.link.epoch;
        let before = self.selection_for_guest();
        let selection = self.selection();
        let (action, default) = match intent {
            Intent::Typed(text) => {
                if self.caret().is_none() {
                    // No block to put a caret in: an empty document, or one the guest has not
                    // read yet. The text goes in at the selection, so what was typed stays.
                    self.end_typing(cx);
                    self.default_edit(selection, &text, true, window, cx);
                    return;
                }
                let blocked = self
                    .caret()
                    .and_then(|c| self.doc.blocks.get(c.spot.block))
                    .is_some_and(|b| matches!(b.kind, Kind::Rule | Kind::Image { .. }));
                if blocked {
                    return;
                }
                let breaks = text.chars().count() == 1
                    && self
                        .link
                        .setup
                        .as_ref()
                        .is_some_and(|s| s.breaks.contains(text.as_str()));
                if breaks || !selection.is_empty() {
                    self.end_typing(cx);
                }
                if !self.typing && !breaks {
                    self.typing = true;
                    self.state.update(cx, |state, _| state.begin_undo_group());
                }
                let applied = self.default_edit(selection.clone(), &text, false, window, cx);
                if text == " " || breaks {
                    self.end_typing(cx);
                }
                (wit::Action::Typed(text), Some(applied))
            }
            Intent::Backspace => {
                let Some(range) = self.default_deletion(false) else {
                    return self.command(wit::Action::Backspace, before, window, cx);
                };
                let in_run = self.typing && selection.is_empty();
                if !in_run {
                    self.end_typing(cx);
                }
                let applied = self.default_edit(range, "", false, window, cx);
                (wit::Action::Backspace, Some(applied))
            }
            Intent::Delete => {
                let Some(range) = self.default_deletion(true) else {
                    return self.command(wit::Action::Delete, before, window, cx);
                };
                self.end_typing(cx);
                let applied = self.default_edit(range, "", false, window, cx);
                (wit::Action::Delete, Some(applied))
            }
            Intent::DeleteWord => return self.command(wit::Action::DeleteWord, before, window, cx),
            Intent::Enter => {
                if self.caret().is_none() || self.doc.src.is_empty() {
                    // The guest has no block to split without a caret, as for typed text. An
                    // empty document (its one block is the placeholder) is the usual case.
                    // Either way Return inserts a line end at the selection.
                    self.end_typing(cx);
                    let nl = self.doc.nl;
                    self.default_edit(selection, nl, true, window, cx);
                    return;
                }
                return self.command(wit::Action::Enter, before, window, cx);
            }
            Intent::Tab(outdent) => {
                return self.command(wit::Action::Tab(outdent), before, window, cx);
            }
            Intent::Wrap(kind, url) => {
                return self.command(
                    wit::Action::Wrap(wit::WrapRequest {
                        kind: wit_wrap(kind),
                        url,
                    }),
                    before,
                    window,
                    cx,
                );
            }
            Intent::ToggleTask(at) => {
                return self.command(wit::Action::ToggleTask(at as u32), before, window, cx);
            }
            Intent::MoveBlock {
                source,
                target,
                after,
            } => {
                return self.command(
                    wit::Action::MoveBlock(wit::MoveRequest {
                        source: source as u32,
                        target: target as u32,
                        after,
                    }),
                    before,
                    window,
                    cx,
                );
            }
            Intent::Table {
                at,
                op,
                row,
                column,
            } => {
                return self.command(
                    wit::Action::Table(wit::TableRequest {
                        at: at as u32,
                        op,
                        row: row as u32,
                        column: column as u32,
                    }),
                    before,
                    window,
                    cx,
                );
            }
            Intent::InsertAfter(at) => {
                return self.command(wit::Action::InsertAfter(at as u32), before, window, cx);
            }
            Intent::Choose {
                id,
                anchor,
                caret,
                file,
            } => {
                return self.command(
                    wit::Action::Choose(wit::Choice {
                        id,
                        anchor: anchor as u32,
                        caret: caret as u32,
                        file,
                    }),
                    before,
                    window,
                    cx,
                );
            }
            Intent::Paste { match_style } => {
                let clip = clipboard(cx, self.base_dir.as_deref());
                let default = (clip.markup.is_none() || match_style)
                    .then(|| clip.plain.clone())
                    .flatten();
                let request = wit::PasteRequest {
                    plain: clip.plain,
                    html: if match_style { None } else { clip.markup }, // core-names: allow field of the blocks-editor interface
                    match_style,
                    image: clip.image,
                };
                let action = wit::Action::Paste(request);
                let Some(text) = default else {
                    return self.command(action, before, window, cx);
                };
                self.end_typing(cx);
                let applied = self.default_edit(selection, &text, false, window, cx);
                self.end_typing(cx);
                (action, Some(applied))
            }
        };
        if self.link.epoch != epoch {
            // The edit made the view read the document again. The new guest's text has it.
            return;
        }
        let version = self.link.version;
        let after = self.selection_for_guest();
        self.send_input(version, action, default, before, after);
    }

    /// An action with no default edit: the view waits for the answer before it does anything
    /// else the person asks.
    fn command(
        &mut self,
        action: wit::Action,
        before: wit::Selection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_typing(cx);
        self.link.version += 1;
        let version = self.link.version;
        self.link.in_flight = Some(version);
        let after = before;
        self.send_input(version, action, None, before, after);
    }

    fn send_input(
        &mut self,
        version: u64,
        action: wit::Action,
        default: Option<wit::Applied>,
        before: wit::Selection,
        after: wit::Selection,
    ) {
        if let Some(worker) = &self.link.worker {
            worker.send(
                version,
                Item {
                    version,
                    change: Change::Input(Box::new(wit::Input {
                        action,
                        default,
                        before,
                        after,
                    })),
                },
            );
        }
    }

    /// Replaces `range` with `text` as the keyboard would, draws it, and returns what changed
    /// for the guest.
    fn default_edit(
        &mut self,
        range: Range<usize>,
        text: &str,
        notify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> wit::Applied {
        self.conversion_none();
        let caret = range.start + text.len();
        let edit = Edit::one(range.clone(), text, caret);
        self.write(&edit, notify, window, cx);
        wit::Applied {
            range: wit::Range {
                start: range.start as u32,
                end: range.end as u32,
            },
            text: text.to_string(),
        }
    }

    /// The bytes Backspace (or Delete with `forward`) removes without asking the guest: the
    /// selection, or one character inside the field's text. Nothing at the edge of a field,
    /// where the format decides what happens.
    fn default_deletion(&self, forward: bool) -> Option<Range<usize>> {
        let selection = self.selection();
        if !selection.is_empty() {
            return Some(selection);
        }
        let caret = self.caret()?;
        let field = self.doc.field(caret.spot)?;
        let block = self.doc.blocks.get(caret.spot.block)?;
        if matches!(block.kind, Kind::Rule | Kind::Image { .. }) || field.text.is_empty() {
            return None;
        }
        let (from, to) = if forward {
            if caret.at >= field.text.len() {
                return None;
            }
            (caret.at, edit::next_boundary(&field.text, caret.at))
        } else {
            if caret.at == 0 {
                return None;
            }
            (edit::previous_boundary(&field.text, caret.at), caret.at)
        };
        let range = field.source_for(from..to);
        (!range.is_empty()).then_some(range)
    }

    pub(super) fn conversion_none(&mut self) {
        self.link.undo_hint = None;
    }

    /// What the guest's answers did, one update at a time.
    pub(super) fn on_update(
        &mut self,
        update: Update<blocks::Answer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match update {
            Update::Stopped(err) => {
                log::warn!("the blocks extension stopped: {err}");
                self.link.stopped = Some(err.to_string());
                self.link.worker = None;
                self.link.in_flight = None;
                // What waited behind a command was typed text the person expects to see. The
                // guest is gone, so it goes in as plain edits.
                while let Some(intent) = self.link.held.pop_front() {
                    if let Intent::Typed(text) = intent {
                        let at = self.selection();
                        self.end_typing(cx);
                        self.default_edit(at, &text, true, window, cx);
                    }
                }
                cx.emit(BlocksViewEvent::Stopped(err.to_string()));
                cx.notify();
            }
            Update::Answer { version, answer } => {
                for step in answer.steps {
                    match step {
                        Step::Open { text, blocks } => {
                            self.link.opened = true;
                            // A new instance read the text as of `version`, so a command
                            // sent before it has no answer coming.
                            if self.link.in_flight.is_some_and(|v| v <= version) {
                                self.link.in_flight = None;
                            }
                            if !self.open_answer(version, text, blocks) {
                                return self.resync(window, cx);
                            }
                        }
                        Step::Edit { version: v, splice } => {
                            if !self.apply_splice(v, splice) {
                                return self.resync(window, cx);
                            }
                            self.link.applied.push(v);
                        }
                        Step::Input {
                            version: v,
                            splice,
                            outcome,
                        } => {
                            if !self.apply_splice(v, splice) {
                                return self.resync(window, cx);
                            }
                            let current = v == self.link.version;
                            if self.link.in_flight == Some(v) {
                                self.link.in_flight = None;
                            }
                            if current {
                                self.apply_outcome(outcome, window, cx);
                            } else {
                                self.link.applied.push(v);
                            }
                        }
                    }
                }
                while self.link.log.front().is_some_and(|(v, _, _)| *v <= version) {
                    self.link.log.pop_front();
                }
                self.settle_diagram();
                cx.notify();
                // What waited behind a command runs now, in order.
                while self.link.in_flight.is_none()
                    && let Some(intent) = self.link.held.pop_front()
                {
                    self.run(intent, window, cx);
                }
            }
        }
    }

    /// The guest and the view disagree on how many blocks there are. A new instance reads the
    /// text again, which brings them back together.
    fn resync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recover(window, cx);
    }

    /// A new instance read the whole text, as of `version`.
    fn open_answer(&mut self, version: u64, text: String, blocks: Vec<wit::Block>) -> bool {
        let blocks: Vec<_> = blocks.into_iter().map(blocks::block).collect();
        let mut doc = Doc::from_parts(&text, blocks);
        let mut fits = true;
        for (v, range, with) in &self.link.log {
            if *v > version {
                fits &= doc.patch(range.clone(), with);
            }
        }
        self.doc = doc;
        self.list.reset(self.doc.blocks.len());
        fits
    }

    /// The blocks the guest made of the text as of `version`, taken into the view's blocks,
    /// which already follow the text changes since.
    fn apply_splice(&mut self, version: u64, splice: wit::Splice) -> bool {
        let first = splice.first as usize;
        let removed = splice.removed as usize;
        let mut blocks: Vec<_> = splice.blocks.into_iter().map(blocks::block).collect();
        for (v, range, with) in &self.link.log {
            if *v > version {
                for block in &mut blocks {
                    if !block.patch(range, with, false) {
                        return false;
                    }
                }
            }
        }
        if first + removed > self.doc.blocks.len() {
            return false;
        }
        let added = blocks.len();
        self.doc.replace_blocks(first, removed, blocks);
        if self.list.item_count() == self.doc.blocks.len() + removed - added {
            self.list.splice(first..first + removed, added);
        } else {
            self.list.reset(self.doc.blocks.len());
        }
        true
    }

    /// What the guest decided the action also does, now that the text is the one it saw.
    fn apply_outcome(
        &mut self,
        outcome: wit::InputResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(popover) = outcome.popover {
            self.slash = Some(Slash {
                at: popover.anchor as usize,
                selected: 0,
                items: popover.items,
            });
        }
        if let Some(edit) = outcome.edit {
            self.apply_result(edit, window, cx);
        } else if let Some(to) = outcome.caret_to {
            let spot = self.spot_with_start(to.offset as usize, to.hint.map(|h| h.field_start));
            self.end_typing(cx);
            self.set_head(to.offset as usize, spot, false, cx);
        }
        self.link.undo_hint = outcome.on_undo.map(|e| (self.link.version, e));
        self.check_slash();
    }

    /// Applies the edit the guest asked for, as part of the undo step of what came before, or
    /// as a step of its own.
    fn apply_result(
        &mut self,
        result: wit::EditResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if result.own_step {
            self.end_typing(cx);
        }
        let changes: Vec<edit::Change> = result
            .changes
            .iter()
            .map(|c| edit::Change {
                range: c.range.start as usize..c.range.end as usize,
                text: c.text.clone(),
            })
            .collect();
        let anchor = self.anchor;
        let head = self.head;
        let edit = Edit {
            changes,
            caret: result.caret as usize,
            select_back: result.select_back as usize,
        };
        self.write(&edit, true, window, cx);
        if result.keep_selection {
            self.anchor = anchor.min(self.doc.src.len());
            self.head = head.min(self.doc.src.len());
            self.push_selection(cx);
        } else if let Some(hint) = result.hint {
            let at = self.head;
            self.hint = self.spot_with_start(at, Some(hint.field_start));
        }
        if result.own_step {
            self.end_typing(cx);
        }
    }

    /// The field at `offset` that starts at `start`, when more than one fits the offset.
    pub(super) fn spot_with_start(&self, offset: usize, start: Option<u32>) -> Option<Spot> {
        let start = start? as usize;
        let ix = self.doc.block_at(offset)?;
        (ix.saturating_sub(1)..(ix + 2).min(self.doc.blocks.len())).find_map(|block| {
            self.doc.blocks[block]
                .fields
                .iter()
                .position(|f| f.start() == start && f.contains(offset))
                .map(|field| Spot { block, field })
        })
    }

    /// What undo does after the typing that just converted: the hint, if no other change came
    /// between.
    pub(super) fn take_undo_hint(&mut self) -> Option<wit::EditResult> {
        let (version, hint) = self.link.undo_hint.take()?;
        (version == self.link.version).then_some(hint)
    }
}

/// What the clipboard has for a paste.
struct Clip {
    plain: Option<String>,
    markup: Option<String>,
    /// A picture, saved next to the document: its path relative to the document.
    image: Option<String>,
}

fn clipboard(cx: &mut Context<BlocksView>, base: Option<&std::path::Path>) -> Clip {
    let item = cx.read_from_clipboard();
    let plain = item.as_ref().and_then(|i| i.text());
    let image = if plain.is_none() {
        item.as_ref().and_then(|i| save_image(i, base))
    } else {
        None
    };
    Clip {
        plain,
        markup: clipboard_markup(),
        image,
    }
}

/// A picture on the clipboard, written next to the document so the text can link it.
fn save_image(item: &gpui::ClipboardItem, base: Option<&std::path::Path>) -> Option<String> {
    use gpui::ClipboardEntry;
    let base = base?;
    let image = item.entries().iter().find_map(|e| match e {
        ClipboardEntry::Image(image) => Some(image),
        _ => None,
    })?;
    let ext = match image.format {
        // core-names: allow pasteboard image formats
        gpui::ImageFormat::Png => "png",
        gpui::ImageFormat::Jpeg => "jpg",
        gpui::ImageFormat::Gif => "gif",
        gpui::ImageFormat::Webp => "webp",
        gpui::ImageFormat::Tiff => "tiff",
        gpui::ImageFormat::Bmp => "bmp",
        // core-names: end
        _ => return None,
    };
    let name = format!("image-{:016x}.{ext}", image.id);
    let path = base.join(&name);
    if !path.exists() {
        std::fs::write(&path, &image.bytes).ok()?;
    }
    Some(name)
}

/// The markup flavour on the general pasteboard. Tests use GPUI's own clipboard, so they never
/// read the person's pasteboard.
#[cfg(all(target_os = "macos", not(test)))]
fn clipboard_markup() -> Option<String> {
    // core-names: allow AppKit pasteboard type name
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML};
    // core-names: end
    let pasteboard = NSPasteboard::generalPasteboard();
    // core-names: allow AppKit pasteboard type name
    // SAFETY: NSPasteboardTypeHTML is a constant AppKit string.
    let markup = pasteboard.stringForType(unsafe { NSPasteboardTypeHTML })?;
    // core-names: end
    Some(markup.to_string())
}

#[cfg(any(not(target_os = "macos"), test))]
fn clipboard_markup() -> Option<String> {
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use gpui::{AppContext as _, EntityInputHandler as _, TestAppContext, VisualTestContext, px};
    use gpui_component::input::{self, EditorState};

    use super::*;
    use crate::component::blocks::fake;
    use crate::theme;

    struct Host {
        state: gpui::Entity<EditorState>,
        md: gpui::Entity<BlocksView>,
    }

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _, div};
            div().size_full().relative().child(self.md.clone()).child(
                div()
                    .absolute()
                    .size_0()
                    .overflow_hidden()
                    .child(input::Editor::new(&self.state)),
            )
        }
    }

    /// The guest scripts are shared by the tests of this process, so they run one at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<BlocksView>, &'a mut VisualTestContext) {
        let (md, cx) = open_unsettled(text, cx);
        settle(&md, cx, |md| md.link.opened);
        (md, cx)
    }

    /// Like `open`, but the guest has not answered yet.
    fn open_unsettled<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<BlocksView>, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
            super::super::super::bind_keys(cx);
        });
        let text = text.to_string();
        let (host, cx) = cx.add_window_view(move |window, cx| {
            let state = cx.new(|cx| EditorState::new(window, cx).default_value(text));
            let md = cx.new(|cx| {
                let mut md = BlocksView::new(state.clone(), None, window, cx);
                md.set_guest(
                    BlocksEnv {
                        runtime: crate::component::shared().unwrap(),
                        env: fake::env(),
                        memory_mb: None,
                        breaks: "*".into(),
                        figures: Vec::new(),
                    },
                    window,
                    cx,
                );
                md
            });
            Host { state, md }
        });
        let md = host.read_with(cx, |h, _| h.md.clone());
        (md, cx)
    }

    /// Lets the worker thread answer, until `done` holds.
    fn settle(
        md: &gpui::Entity<BlocksView>,
        cx: &mut VisualTestContext,
        done: impl Fn(&BlocksView) -> bool,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if md.read_with(cx, |md, _| done(md)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the guest did not answer within 120 s");
    }

    fn quiet(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) {
        let sent = md.read_with(cx, |md, _| md.link.version);
        settle(md, cx, move |md| {
            md.link.log.is_empty() || md.link.applied.last().is_some_and(|v| *v >= sent)
        });
    }

    fn source(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> String {
        md.read_with(cx, |md, _| md.doc().src.clone())
    }

    fn state_text(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> String {
        md.read_with(cx, |md, cx| md.state.read(cx).text().to_string())
    }

    fn type_text(md: &gpui::Entity<BlocksView>, text: &str, cx: &mut VisualTestContext) {
        md.update_in(cx, |md, window, cx| md.type_for_capture(text, window, cx));
    }

    fn edit_result(changes: Vec<(Range<u32>, &str)>, caret: u32) -> wit::EditResult {
        wit::EditResult {
            changes: changes
                .into_iter()
                .map(|(r, text)| wit::Change {
                    range: wit::Range {
                        start: r.start,
                        end: r.end,
                    },
                    text: text.to_string(),
                })
                .collect(),
            caret,
            select_back: 0,
            hint: None,
            keep_selection: false,
            own_step: false,
        }
    }

    /// Types `text` as the keyboard does: one insertion per character.
    fn key_presses(md: &gpui::Entity<BlocksView>, text: &str, cx: &mut VisualTestContext) {
        for ch in text.chars() {
            md.update_in(cx, |md, window, cx| {
                md.replace_text_in_range(None, &ch.to_string(), window, cx)
            });
        }
    }

    /// A fence names a figure module of the extension (`mermaid` in the Markdown manifest fixture) and
    /// draws through it. A fence naming a module the extension does not have stays code.
    #[gpui::test]
    fn a_fence_draws_as_a_figure_only_when_it_names_a_figure_module(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let editor = crate::extensions::fixture_editors(&["markdown"])
            .into_iter()
            .next()
            .unwrap();
        let env = BlocksEnv::from_editor(&editor).unwrap();
        assert_eq!(
            env.figures
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            ["mermaid"]
        );
        let (md, cx) = open("a\n", cx);
        md.update(cx, |md, _| {
            md.link.setup.as_mut().unwrap().figures = env.figures.clone();
            let field = md.doc.blocks[0].fields[0].clone();
            md.doc.blocks[0].fields = vec![field.clone(), field];
            md.doc.blocks[0].fields[1].text = "graph LR;A-->B".into();
            for (lang, figure) in [("mermaid", true), ("Mermaid", true), ("graphviz", false)] {
                md.doc.blocks[0].kind = Kind::Code {
                    fenced: true,
                    lang: lang.into(),
                };
                assert_eq!(md.is_diagram(0), figure, "{lang}");
            }
            // With no figure module loaded, no fence draws as a figure.
            md.link.setup.as_mut().unwrap().figures.clear();
            assert!(!md.is_diagram(0));
        });
    }

    #[gpui::test]
    fn every_key_typed_before_the_first_answer_is_kept(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        for typed in ["fdfdfdd", "caf\u{e9}\u{1f600}"] {
            let (md, cx) = open_unsettled("", cx);
            key_presses(&md, typed, cx);
            assert_eq!(source(&md, cx), typed);
            assert_eq!(state_text(&md, cx), typed);
            settle(&md, cx, |md| md.link.opened);
            quiet(&md, cx);
            assert_eq!(source(&md, cx), typed);
            assert_eq!(state_text(&md, cx), typed);
            let (head, anchor) = md.read_with(cx, |md, _| (md.head, md.anchor));
            assert_eq!((head, anchor), (typed.len(), typed.len()));
        }
    }

    #[gpui::test]
    fn a_block_that_does_not_fit_is_read_again_and_no_key_is_lost(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let (md, cx) = open("abc\n", cx);
        // The block's shown text lost a byte its piece still claims.
        let before = md.read_with(cx, |md, _| md.link.version);
        md.update_in(cx, |md, window, cx| {
            md.select_source(3, 3, window, cx);
            md.doc.blocks[0].fields[0].text.pop();
            md.replace_text_in_range(None, "x", window, cx);
        });
        // The edit is in the text, and a new guest instance was started from it.
        assert_eq!(source(&md, cx), "abcx\n");
        assert_eq!(state_text(&md, cx), "abcx\n");
        assert!(md.read_with(cx, |md, _| md.link.version) > before + 1);
        // Typing goes on before the new instance answers, and nothing is dropped.
        key_presses(&md, "yz", cx);
        settle(&md, cx, |md| md.link.opened);
        quiet(&md, cx);
        assert_eq!(source(&md, cx), "abcxyz\n");
        assert_eq!(state_text(&md, cx), "abcxyz\n");
        let blocks = md.read_with(cx, |md, _| md.doc().blocks.clone());
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        assert_eq!(blocks[0].range, 0..6, "{blocks:?}");
    }

    #[gpui::test]
    fn typing_is_in_the_text_before_the_guest_answers(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        {
            let seen = seen.clone();
            fake::script(move |input| {
                if let wit::Action::Typed(t) = &input.action {
                    seen.lock().unwrap().push(t.clone());
                }
                fake::nothing()
            });
        }
        let (md, cx) = open("one\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(3, 3, window, cx));
        type_text(&md, "xy", cx);
        // No answer has been applied yet, and the text has both characters.
        assert_eq!(source(&md, cx), "onexy\n");
        assert_eq!(state_text(&md, cx), "onexy\n");
        quiet(&md, cx);
        assert_eq!(*seen.lock().unwrap(), ["x", "y"]);
        // The blocks follow the text: the paragraph is as long as the line.
        let range = md.read_with(cx, |md, _| md.doc().blocks[0].range.clone());
        assert_eq!(range, 0..5);
    }

    #[gpui::test]
    fn an_answer_for_older_text_is_not_applied(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        // Every typed character is answered with "!" after the text.
        fake::script(|input| {
            let mut out = fake::nothing();
            if matches!(input.action, wit::Action::Typed(_)) {
                let end = input
                    .default
                    .as_ref()
                    .map_or(0, |d| d.range.end + d.text.len() as u32);
                out.edit = Some(edit_result(vec![(end..end, "!")], end + 1));
            }
            out
        });
        let (md, cx) = open("a\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(1, 1, window, cx));
        // Both characters are typed before either answer is looked at.
        type_text(&md, "bc", cx);
        quiet(&md, cx);
        let text = state_text(&md, cx);
        // The answer for "b" is stale. Only the one for "c" applies, in the text as it is.
        assert_eq!(text.matches('!').count(), 1, "{text:?}");
        assert!(text.starts_with("abc"), "{text:?}");
    }

    #[gpui::test]
    fn what_waits_behind_a_command_runs_after_its_answer(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|input| {
            let mut out = fake::nothing();
            if matches!(input.action, wit::Action::Enter) {
                // Return: a new line after the caret.
                let at = input.before.head;
                out.edit = Some(edit_result(vec![(at..at, "\n")], at + 1));
            }
            out
        });
        let (md, cx) = open("ab\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(2, 2, window, cx));
        md.update_in(cx, |md, window, cx| {
            md.type_for_capture("\n", window, cx);
            md.type_for_capture("c", window, cx);
        });
        // The command has no default, and "c" waits for its answer.
        assert_eq!(source(&md, cx), "ab\n");
        settle(&md, cx, |md| md.doc().src == "ab\nc\n");
        assert_eq!(state_text(&md, cx), "ab\nc\n");
    }

    #[gpui::test]
    fn an_answer_that_asks_for_its_own_step_can_be_undone_alone(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|input| {
            let mut out = fake::nothing();
            if matches!(&input.action, wit::Action::Typed(t) if t == " ") {
                let at = input.default.as_ref().map_or(0, |d| d.range.start + 1);
                let mut edit = edit_result(vec![(at..at, "*")], at + 1);
                edit.own_step = true;
                out.edit = Some(edit);
            }
            out
        });
        let (md, cx) = open("x\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(1, 1, window, cx));
        type_text(&md, "a ", cx);
        quiet(&md, cx);
        assert_eq!(state_text(&md, cx), "xa *\n");
        cx.update(|window, cx| window.dispatch_action(Box::new(input::Undo), cx));
        cx.run_until_parked();
        // The sign went in as its own step; the typing before it stays.
        assert_eq!(state_text(&md, cx), "xa \n");
    }

    #[gpui::test]
    fn a_menu_from_the_guest_filters_locally_and_returns_the_choice(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let chosen: Arc<Mutex<Vec<String>>> = Arc::default();
        {
            let chosen = chosen.clone();
            fake::script(move |input| {
                let mut out = fake::nothing();
                match &input.action {
                    wit::Action::Typed(t) if t == "/" => {
                        let at = input.default.as_ref().map_or(0, |d| d.range.start);
                        let item = |id: &str, label: &str, keywords: &[&str]| wit::PopoverItem {
                            id: id.into(),
                            label: label.into(),
                            hint: String::new(),
                            icon: String::new(),
                            keywords: keywords.iter().map(|k| k.to_string()).collect(),
                            wants_image: false,
                        };
                        out.popover = Some(wit::Popover {
                            anchor: at,
                            items: vec![
                                item("todo", "To-do", &["task"]),
                                item("quote", "Quote", &["blockquote"]),
                            ],
                        });
                    }
                    wit::Action::Choose(c) => chosen.lock().unwrap().push(c.id.clone()),
                    _ => {}
                }
                out
            });
        }
        let (md, cx) = open("x\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(1, 1, window, cx));
        type_text(&md, "\n", cx);
        settle(&md, cx, |md| md.link.in_flight.is_none());
        type_text(&md, "/", cx);
        settle(&md, cx, |md| md.slash.is_some());
        // Typing narrows the menu without asking the guest.
        type_text(&md, "qu", cx);
        let matches = md.read_with(cx, |md, _| md.slash_matches());
        assert_eq!(matches, [1]);
        // Return chooses the item that is left.
        type_text(&md, "\n", cx);
        settle(&md, cx, |_| !chosen.lock().unwrap().is_empty());
        assert_eq!(*chosen.lock().unwrap(), ["quote"]);
    }

    #[gpui::test]
    fn a_guest_that_traps_leaves_the_text_and_tells_the_editor(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let (md, cx) = open("keep\n", cx);
        md.update_in(cx, |md, window, cx| md.select_source(4, 4, window, cx));
        fake::trap_next();
        type_text(&md, "!", cx);
        settle(&md, cx, |md| md.stopped().is_some());
        assert_eq!(state_text(&md, cx), "keep!\n");
        // Later keys leave the text alone: the editor shows the source now.
        type_text(&md, "more", cx);
        assert_eq!(state_text(&md, cx), "keep!\n");
        // Restart opens a new instance on the text as it is.
        md.update_in(cx, |md, window, cx| md.restart_guest(window, cx));
        settle(&md, cx, |md| md.link.opened && md.stopped().is_none());
        type_text(&md, "?", cx);
        assert_eq!(state_text(&md, cx), "keep!?\n");
    }

    /// Writes a `w` x `h` PNG into `dir` and returns its path.
    fn write_png(dir: &std::path::Path, name: &str, w: u32, h: u32) -> String {
        let path = dir.join(name);
        let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let mut encoder = png::Encoder::new(file, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let pixels = [40u8, 120, 200, 255].repeat((w * h) as usize);
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        path.to_string_lossy().into_owned()
    }

    fn top(md: &BlocksView, ix: usize) -> Option<f32> {
        md.block_bounds(ix).map(|b| b.origin.y.as_f32())
    }

    fn bottom(md: &BlocksView, ix: usize) -> Option<f32> {
        md.block_bounds(ix)
            .map(|b| (b.origin.y + b.size.height).as_f32())
    }

    /// Every block that follows a picture starts at or below the picture's bottom.
    fn assert_no_overlap(md: &BlocksView, pictures: &[usize]) {
        for &ix in pictures {
            let (Some(end), Some(next)) = (bottom(md, ix), top(md, ix + 1)) else {
                panic!("block {ix} or the next was not laid out");
            };
            assert!(
                next >= end - 0.5,
                "block {} starts at {next}, above the picture's bottom {end}",
                ix + 1
            );
        }
    }

    fn three_pictures(dir: &std::path::Path) -> String {
        let mut text = String::new();
        for n in 0..3 {
            let path = write_png(dir, &format!("p{n}.png"), 540, 900);
            text.push_str(&format!(
                "![pic {n}]({path})\n# Heading {n}\nA paragraph {n}.\n"
            ));
        }
        text
    }

    /// Opens `text` in a window of `height` px, sized before the guest answers so the pictures
    /// are first laid out as placeholders.
    fn open_sized<'a>(
        text: &str,
        height: f32,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<BlocksView>, &'a mut VisualTestContext) {
        let (md, cx) = open_unsettled(text, cx);
        cx.simulate_resize(gpui::size(px(900.), px(height)));
        settle(&md, cx, |md| md.link.opened);
        cx.run_until_parked();
        (md, cx)
    }

    /// Whether the picture at `path` has finished loading.
    fn loaded(cx: &mut VisualTestContext, path: &str) -> bool {
        cx.update(|window, cx| {
            window
                .get_asset::<gpui::ImgResourceLoader>(
                    &gpui::Resource::Path(std::path::PathBuf::from(path).into()),
                    cx,
                )
                .is_some()
        })
    }

    /// Draws frames until the layout has settled, or panics after 60 s naming what did not hold.
    /// Settled means every picture in `paths` has finished loading (or failing), the guest has
    /// answered every change, no drawn picture waits to be measured again, and every block has
    /// the same bounds in two drawn frames in a row.
    fn settle_layout(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext, paths: &[&str]) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut last: Option<Vec<Option<gpui::Bounds<gpui::Pixels>>>> = None;
        loop {
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let unloaded = paths.iter().find(|path| !loaded(cx, path));
            let (idle, pending, bounds) = md.read_with(cx, |md, _| {
                (
                    md.is_idle(),
                    md.pending_pictures(),
                    (0..md.doc().blocks.len())
                        .map(|ix| md.block_bounds(ix))
                        .collect::<Vec<_>>(),
                )
            });
            let why = if let Some(path) = unloaded {
                format!("the picture {path} has not finished loading")
            } else if !idle {
                "the guest has not answered every change".to_string()
            } else if pending > 0 {
                format!("{pending} drawn pictures are still waiting to be measured again")
            } else if last.as_ref() != Some(&bounds) {
                "the block bounds changed between two drawn frames".to_string()
            } else {
                return;
            };
            assert!(
                std::time::Instant::now() < deadline,
                "the layout did not settle within 60 s: {why}"
            );
            // A changed frame only counts as stable once the next frame repeats it.
            last = Some(bounds);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Settles until the picture at `path` has loaded and the layout has followed.
    fn load(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext, path: &str) {
        settle_layout(md, cx, &[path]);
    }

    /// Types `more` at the end of the text, the way a person adds a picture, and waits for the
    /// guest to answer with `blocks` blocks in all.
    fn append(
        md: &gpui::Entity<BlocksView>,
        more: &str,
        blocks: usize,
        cx: &mut VisualTestContext,
    ) {
        let end = md.read_with(cx, |md, _| md.doc().src.len());
        md.update_in(cx, |md, window, cx| md.select_source(end, end, window, cx));
        md.update_in(cx, |md, window, cx| {
            md.replace_text_in_range(None, more, window, cx)
        });
        settle(md, cx, |md| md.doc().blocks.len() == blocks);
        settle_layout(md, cx, &[]);
    }

    #[gpui::test]
    fn text_below_a_loaded_picture_starts_below_it(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let dir = tempfile::tempdir().unwrap();
        let text = three_pictures(dir.path());
        let (md, cx) = open_sized("intro\n", 300., cx);
        append(&md, &text, 10, cx);
        for n in 0..3 {
            load(
                &md,
                cx,
                &dir.path().join(format!("p{n}.png")).to_string_lossy(),
            );
        }
        md.read_with(cx, |md, _| {
            // A block far below the view may not be measured at all, which is fine. One that is
            // measured has the picture's height.
            let mut measured = 0;
            for ix in [1, 4, 7] {
                if let Some(h) = md.block_height(ix) {
                    assert!(h > 300., "picture {ix} is too short");
                    measured += 1;
                }
            }
            assert!(measured >= 2, "only {measured} pictures were measured");
            // Only blocks the list laid out are compared. A picture that loaded while it was
            // out of view is measured when it scrolls into view, and the block after it keeps
            // the position from the last frame that did lay it out.
            for ix in [1, 4, 7] {
                if md.block_bounds(ix).is_some() && md.block_bounds(ix + 1).is_some() {
                    assert_no_overlap(md, &[ix]);
                }
            }
        });
    }

    #[gpui::test]
    fn a_picture_that_loads_later_fixes_the_layout_again(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let dir = tempfile::tempdir().unwrap();
        let first = write_png(dir.path(), "a.png", 540, 900);
        let (md, cx) = open_sized("intro\n", 300., cx);
        append(&md, &format!("![a]({first})\n# One\ntext\n"), 4, cx);
        load(&md, cx, &first);
        md.read_with(cx, |md, _| {
            assert!(md.block_height(1).unwrap() > 300.);
            assert_no_overlap(md, &[1]);
        });
        // A second picture arrives through the text, after the first has loaded.
        let second = write_png(dir.path(), "b.png", 540, 900);
        append(&md, &format!("![b]({second})\n# Two\ntext\n"), 7, cx);
        load(&md, cx, &second);
        md.read_with(cx, |md, _| {
            assert!(md.block_height(1).unwrap() > 300.);
            assert!(md.block_height(4).unwrap() > 300.);
            assert_no_overlap(md, &[1, 4]);
        });
    }

    #[gpui::test]
    fn a_picture_above_the_view_keeps_the_text_in_view_in_place(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let dir = tempfile::tempdir().unwrap();
        let text = three_pictures(dir.path());
        let (md, cx) = open_sized("intro\n", 300., cx);
        append(&md, &text, 10, cx);
        // The last paragraph is in view, below all three pictures.
        md.update(cx, |md, _| md.scroll_to_block(9, px(0.)));
        settle_layout(&md, cx, &[]);
        let before = md.read_with(cx, |md, _| top(md, 9));
        for n in 0..3 {
            load(
                &md,
                cx,
                &dir.path().join(format!("p{n}.png")).to_string_lossy(),
            );
            let after = md.read_with(cx, |md, _| top(md, 9));
            let (Some(before), Some(after)) = (before, after) else {
                panic!("block 9 was not in view");
            };
            assert!(
                (before - after).abs() <= 1.,
                "after picture {n} it moved from {before} to {after}"
            );
        }
    }

    #[gpui::test]
    fn a_missing_picture_shows_its_alt_text_and_leaves_room(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        fake::script(|_| fake::nothing());
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.png").to_string_lossy().into_owned();
        let text_file = dir.path().join("note.png");
        std::fs::write(&text_file, "not an image").unwrap();
        let text = format!(
            "![gone]({missing})\n# One\n![bad]({})\n# Two\n",
            text_file.to_string_lossy()
        );
        let (md, cx) = open_sized(&text, 2000., cx);
        settle_layout(&md, cx, &[&missing, &text_file.to_string_lossy()]);
        md.read_with(cx, |md, _| {
            for ix in [0, 2] {
                let h = md.block_height(ix).unwrap();
                assert!(h > 0. && h < 100., "block {ix} is {h} px tall");
            }
            assert_no_overlap(md, &[0, 2]);
        });
        // The alt text box and the caption are drawn, with text in them.
        for selector in ["picture-alt", "picture-caption"] {
            let b = cx.debug_bounds(selector);
            assert!(
                b.is_some_and(|b| b.size.width > px(20.) && b.size.height > px(10.)),
                "{selector} is not drawn: {b:?}"
            );
        }
    }

    /// An empty document has a block to draw the caret in, and the caret is at 0.
    #[gpui::test]
    fn an_empty_document_has_a_caret_on_its_first_line(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (md, cx) = open("", cx);
        md.update_in(cx, |md, window, cx| {
            window.focus(&md.focus, cx);
        });
        cx.run_until_parked();
        md.read_with(cx, |md, _| {
            assert!(!md.doc().blocks.is_empty(), "no block for the caret");
            let caret = md.caret().unwrap();
            assert_eq!((caret.spot.block, caret.spot.field, caret.at), (0, 0, 0));
        });
    }

    /// Return in an empty document inserts the line end itself, because the guest has no block
    /// to split there.
    #[gpui::test]
    fn return_in_an_empty_document_inserts_a_line_end(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (md, cx) = open("", cx);
        md.update_in(cx, |md, window, cx| md.submit(Intent::Enter, window, cx));
        quiet(&md, cx);
        assert_eq!(state_text(&md, cx), "\n");
        md.read_with(cx, |md, _| assert_eq!(md.caret_offset(), 1));
    }

    /// Typing into an empty document inserts text, and deleting it all leaves the caret.
    #[gpui::test]
    fn typing_then_deleting_everything_keeps_the_caret(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (md, cx) = open("", cx);
        type_text(&md, "a", cx);
        quiet(&md, cx);
        assert_eq!(state_text(&md, cx), "a");
        md.update_in(cx, |md, _, cx| md.select_all(cx));
        md.update_in(cx, |md, window, cx| md.backspace(window, cx));
        quiet(&md, cx);
        assert_eq!(state_text(&md, cx), "");
        md.read_with(cx, |md, _| {
            assert!(!md.doc().blocks.is_empty(), "no block for the caret");
            let caret = md.caret().unwrap();
            assert_eq!(caret.at, 0);
            assert_eq!(md.caret_offset(), 0);
        });
    }

    /// A click in the page area below the first line puts the caret on the first line.
    #[gpui::test]
    fn a_click_below_the_first_line_focuses_the_empty_page(cx: &mut TestAppContext) {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let (md, cx) = open("", cx);
        cx.simulate_click(gpui::point(px(200.), px(400.)), gpui::Modifiers::none());
        md.update_in(cx, |md, window, _| assert!(md.focus.is_focused(window)));
        md.read_with(cx, |md, _| {
            assert_eq!(md.caret_offset(), 0);
            assert!(md.caret().is_some());
        });
        type_text(&md, "a", cx);
        quiet(&md, cx);
        assert_eq!(state_text(&md, cx), "a");
    }
}
