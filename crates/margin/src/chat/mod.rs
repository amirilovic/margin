//! The chat margin. Each tab owns one [`ChatPanel`]: the file's transcript,
//! the composer, the agent picker and the history popover.
//!
//! The panel is the GPUI half of the chat. Its tokio half (`actor`) owns
//! T3a's `FileChat`; `buffer` lets the agent core reach the tab's editor.

pub mod actor;
pub mod buffer;
mod commands;
pub mod control;
pub(crate) mod history;
mod links;
mod paste;
mod picker;
pub use picker::{PickerColumn, PickerRow};
mod quote;
pub use quote::SelectionAsk;
mod tools;
mod view;

pub use commands::SLASH_WAIT_MS;
use commands::SlashMenu;
pub use tools::CallClass;

use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, ScrollHandle, SharedString,
    Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, RopeExt, TextareaState};
use margin_agent::PromptContext;
use margin_agent::chat_store::{
    Attachment, ChatStore, LOST_SESSION_TEXT, QueuedDraft, TranscriptItem, UNKNOWN_AGENT,
    attachments_dir,
};
use margin_agent::client::SteerOutcome;
use margin_agent::events::{
    AgentCommand, ModelSelector, PlanItem, SessionEvent, ToolStatus, command_in,
};
use margin_agent::file_chat::{Canceller, Steerer};
use margin_agent::history::{EntryKind, History, HistoryEntry};
use margin_agent::policy::{Decision, canonical};
use margin_agent::tools::{FilteredTools, ToolError};
use tokio::sync::mpsc as tokio_mpsc;

use crate::agents::{AgentHub, AppPolicy, PermissionRequest};
use crate::editors::{TextDocument, TextEditor};
use crate::extensions::agent::{ExtensionBuffer, ExtensionTools};
use crate::extensions::{ExtensionView, ExtensionViewEvent};
pub use actor::SaveRequest;
use actor::{ActorSetup, Command, Update};
use buffer::{BufferOp, EditorBuffer, narrow_edit};

pub use history::{agent_tile, clock_icon, describe_change};

gpui::actions!(
    chat,
    [
        /// Stops the running turn: ⌘. or Esc in the chat.
        StopTurn
    ]
);

/// What the panel tells the window.
pub enum ChatPanelEvent {
    /// Margin wrote the file after an agent turn, undo or restore.
    FileSaved,
    /// A turn ended. The window checks the file on disk again, since it left
    /// disk changes to the chat while the turn ran.
    TurnEnded,
    /// Open a file in a tab, for example the agents config.
    OpenPath(PathBuf),
    /// The agent's first save went to another file, and the chat moved there: the tab follows.
    Moved(PathBuf),
    /// The agent asks to save the untitled tab at a path. The window answers the request.
    SaveUntitled(SaveRequest),
    /// An undo or a restore ended, with the step it recorded or the reason it failed.
    UndoFinished(Result<HistoryEntry, String>),
}

/// The editor a chat works on.
#[derive(Clone)]
pub enum PanelEditor {
    Text(Entity<TextEditor>),
    Extension(Entity<ExtensionView>),
    /// A media view: no document, no selection and no editor tools.
    Preview(crate::editors::MediaKind),
}

impl PanelEditor {
    fn text(&self) -> Option<&Entity<TextEditor>> {
        match self {
            PanelEditor::Text(editor) => Some(editor),
            PanelEditor::Extension(_) | PanelEditor::Preview(_) => None,
        }
    }

    /// The document as bytes, for Restore: a text editor's text, or the file on disk for an
    /// extension editor, which keeps the document in its own process.
    fn bytes(&self, path: Option<&std::path::Path>, cx: &App) -> Option<Vec<u8>> {
        match self {
            PanelEditor::Text(editor) => Some(editor.read(cx).text(cx).into_bytes()),
            // A file the editor opens by path (a video) is not read: Margin keeps no copy of it.
            PanelEditor::Extension(view) => {
                let path = path?;
                if view.read(cx).editor().opens_by_path(path) {
                    None
                } else {
                    std::fs::read(path).ok()
                }
            }
            // A preview keeps no versions.
            PanelEditor::Preview(_) => None,
        }
    }
}

/// One row of the transcript.
#[derive(Debug)]
pub enum ChatItem {
    User {
        text: String,
        context: Option<String>,
        /// The part of an earlier message the question is about.
        quote: Option<String>,
        attachments: Vec<Attachment>,
        /// Who sent it from outside the window, for example `claude`. `None` for a message the
        /// person typed.
        sender: Option<String>,
    },
    Agent {
        text: String,
    },
    Thought {
        text: String,
        open: bool,
    },
    Tool {
        id: String,
        title: String,
        /// The ACP tool kind: `search`, `read`, `edit`, `execute`, `fetch`, `think`, `other`.
        kind: String,
        /// What the call did, from its kind, title and input; kept up to date with them.
        class: CallClass,
        status: ToolStatus,
        input: Option<String>,
        output: Option<String>,
        /// Whether the call's input and output show, inside an expanded group.
        open: bool,
    },
    Plan {
        entries: Vec<PlanItem>,
    },
    /// The Edited card for an agent's change.
    Edited {
        entry_id: String,
        summary: String,
        bytes: usize,
        /// For example `Lines 3–6` and `+4 lines`, when known.
        change: Option<(String, String)>,
    },
    /// A step that is not an agent change: an undo, a restore.
    Step {
        text: String,
    },
    Notice {
        text: String,
    },
    Error {
        text: String,
    },
    Permission {
        /// `r<n>`, unique while Margin runs.
        id: String,
        title: String,
        /// The ACP tool kind of the request.
        kind: String,
        state: PermissionState,
    },
}

#[derive(Debug)]
pub enum PermissionState {
    Pending(Option<tokio::sync::oneshot::Sender<Decision>>),
    Allowed,
    Denied,
    Cancelled,
}

/// Bytes to keep with the chat as an attachment, written by `ChatPanel::attach_bytes`.
struct AttachJob {
    /// The start of the file name, before the time stamp.
    stem: &'static str,
    ext: &'static str,
    /// The chip's name.
    chip: &'static str,
    /// What the write failure message calls it: "image" or "text".
    noun: &'static str,
    bytes: Vec<u8>,
    /// The picture's format when it must become PNG first.
    convert: Option<gpui::ImageFormat>,
}

/// A message sent while a turn runs, waiting in the queue above the composer. It keeps the
/// attachments and the selection context it had when it was sent.
#[derive(Debug, Clone)]
pub struct QueuedMessage {
    pub id: u64,
    pub text: String,
    pub context: Option<PromptContext>,
    /// The chip label shown in the transcript, for example `Lines 3–5`.
    pub context_label: Option<String>,
    pub attachments: Vec<Attachment>,
}

impl QueuedMessage {
    fn draft(&self) -> QueuedDraft {
        QueuedDraft {
            text: self.text.clone(),
            quote: self.context.as_ref().and_then(|c| c.quote.clone()),
            attachments: self.attachments.clone(),
        }
    }
}

/// The person's selection, shown as a chip in the composer.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionChip {
    /// The byte range in a text editor; empty for an extension editor.
    pub range: Range<usize>,
    pub label: String,
    /// An extension editor's address for the selection, which its tools accept.
    pub address: Option<String>,
    /// The sentence the agent gets about the selection, when the page wrote its own.
    pub about: Option<String>,
}

/// The agent menu while it is open.
pub struct PickerState {
    /// The list the highlight is in.
    pub column: PickerColumn,
    /// The highlighted agent, by registry id, so it stays right when the list changes.
    pub agent: Option<String>,
    /// The highlighted model, by id. `None` while the models are not known yet or the filter
    /// matches none.
    pub model: Option<String>,
    /// The list Down came from when it went to "Agent settings…", where Up goes back to.
    pub settings_from: PickerColumn,
    /// What the person typed to narrow the model list.
    pub filter: String,
    /// The text cursor in the filter, as a character index.
    pub cursor: usize,
    pub focus: FocusHandle,
    pub agents_scroll: gpui::ScrollHandle,
    pub models_scroll: gpui::ScrollHandle,
}

/// A whole agent turn undone with ⌘Z or put back with ⇧⌘Z; `after` is the text the turn left.
#[derive(Clone, Debug)]
enum TurnOp {
    Undo { after: String },
    Redo { after: String },
}

/// A left press on a link in an agent row, waiting for its release.
struct LinkPress {
    ix: usize,
    href: gpui::SharedString,
    at: gpui::Point<gpui::Pixels>,
    /// The library's own click handler already opened the link.
    opened: bool,
}

pub struct ChatPanel {
    path: Option<PathBuf>,
    /// The tools of the open document as the agent sees them, `None` until the chat is set up
    /// for a file. `margin call` runs them too.
    document_tools: Option<Arc<FilteredTools>>,
    file_name: SharedString,
    editor: Option<PanelEditor>,
    /// For a text tab, the extension editor whose exporter module exports it.
    text_exporter: Option<Arc<crate::extensions::manifest::FileEditor>>,
    items: Vec<ChatItem>,
    /// Registry id of the agent this chat uses.
    agent: Option<String>,
    models: Option<ModelSelector>,
    /// The commands and skills the current agent reported. `None` until it reports any, and
    /// again after the chat switches agent.
    agent_commands: Option<Vec<AgentCommand>>,
    /// The commands shown are the agent's saved list from an earlier session, not a live report.
    /// The session's own report replaces them.
    commands_saved: bool,
    /// Why the agent's last background start failed, for the menus. Cleared when it starts again.
    start_error: Option<String>,
    /// A model picked while the agent may still report the old one. It wins over a `Models`
    /// update until one carries it, so a reply in flight cannot put the old model back.
    picked_model: Option<String>,
    /// The composer's width, measured when it lays out, for the agent menu above it.
    composer_width: std::rc::Rc<std::cell::Cell<f32>>,
    running: bool,
    /// The running turn is one the agent started on its own.
    own_turn: bool,
    /// The person pressed Stop during the agent's own turn.
    stopped_own_turn: bool,
    connecting: bool,
    canceller: Option<Canceller>,
    /// Sends queued messages into the running turn, once the session is open.
    steerer: Option<Steerer>,
    /// Messages sent during a turn, in order. The one being steered stays at the front until
    /// the agent answers.
    queue: VecDeque<QueuedMessage>,
    next_message_id: u64,
    /// The queued message a steer is in flight for.
    steering_id: Option<u64>,
    /// The agent refused or missed a steered message this turn, so the rest wait for the turn
    /// to end.
    steer_failed: bool,
    /// The turn ended with an error: the queue waits for Resume.
    paused: bool,
    /// How many times Stop was pressed. A steer answer from before the last Stop is stale.
    generation: u64,
    /// Stop was pressed and the turn has not ended yet.
    /// Margin's data folder, to keep the queue when the panel goes.
    data: Option<margin_agent::DataDir>,
    commands: Option<tokio_mpsc::UnboundedSender<Command>>,
    policy: Option<Arc<AppPolicy>>,
    composer: Entity<TextareaState>,
    selection: Option<SelectionChip>,
    /// The quote of an earlier message in the composer, sent with the next message.
    quote: Option<String>,
    /// The "Ask about this" button, while text in a message is selected.
    selection_ask: Option<SelectionAsk>,
    /// The message row the mouse went down in, for the selection it starts.
    pressed_row: Option<usize>,
    /// The row and href of the link under the pointer. gpui-base 1.1.0 skips a link on release
    /// whenever a press left a selection, even an empty one, so a click that moves a little
    /// would not open. The row opens the link itself from this and `link_press`.
    hovered_link: Option<(usize, gpui::SharedString)>,
    /// The press that started on a link. See `hovered_link`.
    link_press: Option<LinkPress>,
    /// A selection whose chip the person removed.
    dismissed: Option<SelectionChip>,
    picker: Option<PickerState>,
    /// The `/` menu above the composer, while it is open.
    slash: Option<SlashMenu>,
    /// The query the person closed the menu on with Esc. It stays closed until the query changes.
    slash_dismissed: Option<String>,
    /// The agent did not report commands in time, or did not start: the loading row is over.
    slash_gave_up: bool,
    slash_timer: Option<Task<()>>,
    /// When the agent's session opened, which the loading row's wait counts from.
    slash_opened_at: Option<Instant>,
    slash_scroll: ScrollHandle,
    history_open: bool,
    /// A short message in the history popover, such as an undo refusal.
    history_message: Option<String>,
    /// The last agent turn's history entry and the text it left, for ⌘Z.
    undo_turn: Option<(String, String)>,
    /// After ⌘Z undid a turn: the text the turn left and the text the undo left, for ⇧⌘Z.
    redo_turn: Option<(String, String)>,
    /// A ⌘Z or ⇧⌘Z of a whole turn waiting for its history step.
    pending_turn_op: Option<TurnOp>,
    /// The file as it was when the tab opened, for Restore.
    opened: Option<(Vec<u8>, SystemTime)>,
    scroll: ScrollHandle,
    /// Whether the transcript follows new output. The wheel turns it off when the reader scrolls
    /// up; Jump to end, a send and scrolling back to the end turn it on.
    follow: bool,
    /// The chat's tokio task, aborted when the panel goes or changes file.
    actor: Option<tokio::task::JoinHandle<()>>,
    /// Set by Stop, read by the tokio side before it sends a prompt.
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    /// Set while the tab is untitled, so a chat opened then offers the agent `save_draft`.
    untitled: Arc<std::sync::atomic::AtomicBool>,
    /// The sender the policy routes this chat's permission requests to.
    updates_tx: Option<futures::channel::mpsc::UnboundedSender<Update>>,
    /// What the control connection reads: the feed and how the last turn ended.
    ctl: control::ControlState,
    /// Files and images attached in the composer, sent with the next message.
    attachments: Vec<Attachment>,
    /// Expanded tool groups, by the index of their first call.
    open_groups: HashSet<usize>,
    /// Whether each code span in the agent's text names a file, so a redraw does not stat it again.
    link_cache: std::cell::RefCell<std::collections::HashMap<String, bool>>,
    /// When the agent's text last grew, so the working dots wait while it streams.
    last_text_at: Option<Instant>,
    /// Redraws once the agent's text has gone quiet, to bring the dots back.
    quiet_timer: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// How long the agent's text has to stay unchanged before the working dots show again.
const TEXT_QUIET: Duration = Duration::from_millis(600);

impl EventEmitter<ChatPanelEvent> for ChatPanel {}

impl ChatPanel {
    pub fn new(
        path: Option<PathBuf>,
        file_name: impl Into<SharedString>,
        editor: Option<PanelEditor>,
        text_exporter: Option<Arc<crate::extensions::manifest::FileEditor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match &editor {
            Some(PanelEditor::Extension(_)) => {
                "Ask about this file, or select something in it to add it"
            }
            Some(PanelEditor::Preview(_)) => "Ask about this file",
            _ => "Ask about this file, or select lines to add them",
        };
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let mut subscriptions = vec![cx.subscribe_in(
            &composer,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                    // The send button greys out while there is nothing to send.
                    InputEvent::Change => {
                        this.sync_slash(cx);
                        cx.notify()
                    }
                    _ => {}
                }
            },
        )];
        match &editor {
            Some(PanelEditor::Text(editor)) => {
                let state = editor.read(cx).state().clone();
                subscriptions.push(cx.observe(&state, |this: &mut Self, _, cx| {
                    this.refresh_selection(cx);
                }));
                // The element selected in a rendered page, and Rendered or Source mode.
                subscriptions.push(cx.observe(editor, |this: &mut Self, _, cx| {
                    this.refresh_selection(cx);
                }));
            }
            Some(PanelEditor::Extension(view)) => {
                subscriptions.push(cx.subscribe(
                    view,
                    |this: &mut Self, _, event: &ExtensionViewEvent, cx| {
                        if matches!(event, ExtensionViewEvent::SelectionChanged) {
                            this.refresh_selection(cx);
                        }
                    },
                ));
            }
            Some(PanelEditor::Preview(_)) | None => {}
        }
        let opened = editor
            .as_ref()
            .and_then(|e| e.bytes(path.as_deref(), cx))
            .map(|bytes| (bytes, SystemTime::now()));
        let mut this = Self {
            path: None,
            document_tools: None,
            file_name: file_name.into(),
            editor,
            text_exporter,
            items: Vec::new(),
            agent: None,
            models: None,
            agent_commands: None,
            commands_saved: false,
            start_error: None,
            picked_model: None,
            composer_width: Default::default(),
            running: false,
            own_turn: false,
            stopped_own_turn: false,
            connecting: false,
            canceller: None,
            steerer: None,
            queue: VecDeque::new(),
            next_message_id: 0,
            steering_id: None,
            steer_failed: false,
            paused: false,
            generation: 0,
            data: None,
            commands: None,
            policy: None,
            composer,
            selection: None,
            quote: None,
            selection_ask: None,
            pressed_row: None,
            hovered_link: None,
            link_press: None,
            dismissed: None,
            picker: None,
            slash: None,
            slash_dismissed: None,
            slash_gave_up: false,
            slash_timer: None,
            slash_opened_at: None,
            slash_scroll: ScrollHandle::new(),
            history_open: false,
            history_message: None,
            undo_turn: None,
            redo_turn: None,
            pending_turn_op: None,
            opened,
            scroll: ScrollHandle::new(),
            follow: true,
            actor: None,
            stop_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            untitled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            updates_tx: None,
            ctl: control::ControlState::default(),
            attachments: Vec::new(),
            open_groups: HashSet::new(),
            link_cache: Default::default(),
            last_text_at: None,
            quiet_timer: None,
            _tasks: Vec::new(),
            _subscriptions: subscriptions,
        };
        // An agent installed, added or chosen in Settings: a chat without a usable agent starts
        // with it.
        this._subscriptions
            .push(cx.observe_global::<AgentHub>(|this: &mut Self, cx| this.refresh_agent(cx)));
        this._subscriptions
            .push(
                cx.observe_global::<crate::settings::SettingsStore>(|this: &mut Self, cx| {
                    this.refresh_agent(cx)
                }),
            );
        this.set_path(path, window, cx);
        this
    }

    /// Whether the chat has an agent it can start: one that is installed.
    pub fn has_usable_agent(&self, cx: &App) -> bool {
        let (Some(agent), Some(hub)) = (self.agent.as_deref(), AgentHub::global(cx)) else {
            return false;
        };
        hub.installed().any(|d| d.spec.id == agent)
    }

    /// Whether the chat shows "Set up a chat agent": it could run, but no agent can be used.
    pub fn needs_agent_setup(&self, cx: &App) -> bool {
        self.commands.is_some() && !self.has_usable_agent(cx)
    }

    /// The agents or the settings changed: a chat whose agent cannot be used moves to the
    /// default agent, when there is one now.
    fn refresh_agent(&mut self, cx: &mut Context<Self>) {
        self.take_saved_lists(cx);
        if self.commands.is_none() || self.has_usable_agent(cx) {
            return;
        }
        let Some(hub) = AgentHub::global(cx) else {
            return;
        };
        let settings = crate::settings::get(cx);
        let next = hub.default_agent(&settings);
        if next == self.agent {
            return;
        }
        self.agent = next.clone();
        match next {
            Some(agent) => {
                if let Some(commands) = &self.commands {
                    let _ = commands.send(Command::SwitchAgent {
                        agent: agent.clone(),
                    });
                }
                // The new agent's own model wins; the default model starts a chat that has none.
                let fallback = settings
                    .default_model
                    .clone()
                    .filter(|_| Some(&agent) == settings.default_agent.as_ref());
                self.show_agent_chat(&agent, fallback, cx);
            }
            None => {
                self.models = None;
                self.agent_commands = None;
                self.commands_saved = false;
                self.reset_slash();
                cx.notify();
            }
        }
    }

    /// Shows `agent`'s chat of this file: its saved messages, or the empty chat when it has
    /// none, and its model. The composer, its attachments and the queue stay as they are.
    /// Call it after `Command::SwitchAgent`, which forgets a model that waits for the session.
    /// `fallback_model` applies when the agent's chat has no saved model.
    pub(crate) fn show_agent_chat(
        &mut self,
        agent: &str,
        fallback_model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (items, saved_model) = match (&self.data, &self.path) {
            (Some(data), Some(path)) => load_agent_chat(data, path, agent),
            _ => (Vec::new(), None),
        };
        self.items = items;
        self.open_groups.clear();
        self.undo_turn = None;
        self.redo_turn = None;
        self.pending_turn_op = None;
        self.models = AgentHub::global(cx).and_then(|h| h.models_for(agent).cloned());
        self.agent_commands = AgentHub::global(cx)
            .and_then(|h| h.commands_for(agent))
            .map(<[AgentCommand]>::to_vec);
        self.commands_saved = self.agent_commands.is_some();
        self.start_error = None;
        self.reset_slash();
        self.picked_model = None;
        if let Some(model) = saved_model.or(fallback_model) {
            self.picked_model = Some(model.clone());
            if let Some(commands) = &self.commands {
                let _ = commands.send(Command::SetModel(model.clone()));
            }
            if let Some(models) = &mut self.models
                && models.options.iter().any(|o| o.id == model)
            {
                models.current = model;
            }
        }
        self.follow = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub fn file_name(&self) -> &SharedString {
        &self.file_name
    }

    /// Whether the tab is an untitled draft. The agent can save a draft with `save_draft`, so a
    /// chat that opens while this is set lists the tool.
    pub fn set_untitled(&self, untitled: bool) {
        self.untitled
            .store(untitled, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn set_file_name(&mut self, file_name: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.file_name = file_name.into();
        cx.notify();
    }

    /// The agent's state for `margin list`: `needs_approval`, `connecting`, `running` or `idle`.
    pub fn agent_state(&self) -> &'static str {
        let waiting = self.items.iter().any(|item| {
            matches!(
                item,
                ChatItem::Permission {
                    state: PermissionState::Pending(_),
                    ..
                }
            )
        });
        if waiting {
            "needs_approval"
        } else if self.connecting {
            "connecting"
        } else if self.running {
            "running"
        } else {
            "idle"
        }
    }

    /// Whether a turn is running, so the window leaves disk changes to the
    /// chat until it ends.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Whether a turn runs, the person's or the agent's own. A tool that changes the document
    /// must not run then.
    pub fn in_turn(&self) -> bool {
        self.running
    }

    /// The open document's tools, the same instance the agent's MCP server uses. `None` when the
    /// tab has no chat.
    pub fn document_tools(&self) -> Option<Arc<FilteredTools>> {
        self.document_tools.clone()
    }

    /// Sends a call of a tool that changes the document to the chat's actor, which runs it after
    /// the command in front of it and answers on `reply` before `deadline` or with a timeout.
    /// Returns false when the chat has no actor.
    pub fn send_tool_call(
        &self,
        name: String,
        args: serde_json::Value,
        deadline: std::time::Instant,
        reply: std::sync::mpsc::Sender<Result<serde_json::Value, ToolError>>,
    ) -> bool {
        self.commands.as_ref().is_some_and(|commands| {
            commands
                .send(Command::CallTool {
                    name,
                    args,
                    deadline,
                    reply,
                })
                .is_ok()
        })
    }

    pub fn agent(&self) -> Option<&str> {
        self.agent.as_deref()
    }

    pub fn items(&self) -> &[ChatItem] {
        &self.items
    }

    pub fn selection_chip(&self) -> Option<&SelectionChip> {
        self.selection
            .as_ref()
            .filter(|s| self.dismissed.as_ref() != Some(*s))
    }

    pub fn models(&self) -> Option<&ModelSelector> {
        self.models.as_ref()
    }

    /// The commands and skills the current agent reported. `None` means it has not reported any
    /// yet, `Some(&[])` that it has none.
    pub fn commands(&self) -> Option<&[AgentCommand]> {
        self.agent_commands.as_deref()
    }

    /// Whether the commands shown are the saved list of an earlier session, not a live report.
    pub fn commands_are_saved(&self) -> bool {
        self.commands_saved
    }

    /// Why the agent's last background start failed, until it starts again.
    pub fn start_error(&self) -> Option<&str> {
        self.start_error.as_deref()
    }

    /// Whether `text` runs one of the current agent's commands.
    fn is_command(&self, text: &str) -> bool {
        self.agent_commands
            .as_deref()
            .is_some_and(|commands| command_in(text, commands).is_some())
    }

    pub fn history_open(&self) -> bool {
        self.history_open
    }

    pub fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    /// Point the chat at another file, after Save As, or set it up first.
    /// Loads the saved transcript and starts the chat's tokio side.
    pub fn set_path(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        // Messages still waiting follow the tab to its new file, as text in the composer.
        let carried: Vec<QueuedDraft> = self.queue.drain(..).map(|m| m.draft()).collect();
        self.save_queue();
        self.detach();
        self.quote = None;
        self.selection_ask = None;
        self.pressed_row = None;
        self.restore_to_composer(carried, window, cx);
        self.path = path.clone();
        self.document_tools = None;
        self.running = false;
        self.connecting = false;
        self.undo_turn = None;
        self.redo_turn = None;
        self.pending_turn_op = None;
        self.items.clear();
        self.attachments.clear();
        self.open_groups.clear();
        self.reset_slash();
        self.last_text_at = None;
        self.quiet_timer = None;
        self._tasks.clear();
        // After Save As, "the version when opened" is the one just saved.
        self.opened = self
            .editor
            .as_ref()
            .and_then(|e| e.bytes(path.as_deref(), cx))
            .map(|bytes| (bytes, SystemTime::now()));
        let (Some(path), Some(editor)) = (path, self.editor.clone()) else {
            cx.notify();
            return;
        };
        let Some(hub) = AgentHub::global(cx) else {
            cx.notify();
            return;
        };
        let data = hub.data().clone();
        // Messages that were queued when Margin last closed come back as a draft.
        let saved_queue = ChatStore::new(&data).take_queue(&canonical(&path));
        self.data = Some(data.clone());
        let settings = crate::settings::get(cx);
        let default_agent = hub.default_agent(&settings);
        let pool = hub.pool();
        let options = hub.options();
        let policy = hub.policy();

        // The saved chat comes back as it was; the agent connects on the
        // first prompt.
        let record = ChatStore::new(&data).load(&canonical(&path)).ok().flatten();
        // The agent the chat last used, while it is still installed; otherwise the default.
        let saved_agent = record
            .as_ref()
            .and_then(|r| r.agent.clone())
            .filter(|a| hub.installed().any(|d| &d.spec.id == a));
        // A chat that starts on the default agent starts on the default model too, unless the
        // agent's chat has a model of its own.
        let default_model = settings
            .default_model
            .clone()
            .filter(|_| saved_agent.is_none() && default_agent == settings.default_agent);
        let shown = saved_agent
            .or_else(|| default_agent.clone())
            .or_else(|| record.as_ref().and_then(|r| r.agent.clone()));
        self.agent = shown.clone();
        self.models = self
            .agent
            .as_deref()
            .and_then(|a| AgentHub::global(cx).and_then(|h| h.models_for(a)).cloned());
        self.agent_commands = self.agent.as_deref().and_then(|a| {
            AgentHub::global(cx)
                .and_then(|h| h.commands_for(a))
                .map(<[AgentCommand]>::to_vec)
        });
        self.commands_saved = self.agent_commands.is_some();
        self.start_error = None;
        let saved_model = shown.as_deref().and_then(|agent| {
            let (items, model) = load_agent_chat(&data, &path, agent);
            self.items = items;
            model
        });
        let start_model = saved_model.or(default_model);
        self.follow = true;
        self.scroll.scroll_to_bottom();
        self.restore_to_composer(saved_queue, window, cx);

        let (ops_tx, ops_rx) = unbounded::<BufferOp>();
        let (updates_tx, updates_rx) = unbounded::<Update>();
        let (commands_tx, commands_rx) = tokio_mpsc::unbounded_channel();
        policy.register(&path, &updates_tx);
        self.updates_tx = Some(updates_tx.clone());
        let (buffer, tools, write_to): (Arc<dyn margin_agent::TextBuffer>, Option<_>, _) =
            match &editor {
                PanelEditor::Text(editor) => {
                    let text = editor.read(cx).text(cx);
                    let mut buffer = EditorBuffer::new(ops_tx, text);
                    if editor.read(cx).can_render(cx) {
                        buffer = buffer.with_rendered_page();
                    }
                    let buffer = Arc::new(buffer);
                    // A text tab with an exporter module gets the export tools next to the text
                    // tools. The text is read through the buffer when an export starts.
                    let tools = self.text_exporter.as_ref().map(|exporter| {
                        let inner = margin_agent::FileChat::text_tools(&path, buffer.clone());
                        let source: crate::export::text::TextSource = {
                            let buffer = buffer.clone();
                            Arc::new(move || margin_agent::TextBuffer::text(buffer.as_ref()))
                        };
                        crate::export::agent::wrap_text(
                            inner,
                            exporter,
                            &self.file_name,
                            &path,
                            &self.untitled,
                            source,
                            crate::export::text::Themes::current(cx),
                            Some(Arc::new(crate::component::imports::Imports::current(
                                exporter, cx,
                            ))),
                        )
                    });
                    (buffer as Arc<dyn margin_agent::TextBuffer>, tools, None)
                }
                PanelEditor::Extension(view) => {
                    let view = view.read(cx);
                    let link = view.link();
                    let spec = view.editor().clone();
                    let tools: Arc<dyn margin_agent::tools::EditorTools> =
                        Arc::new(ExtensionTools::new(spec.tools.clone(), link.clone()));
                    let tools =
                        crate::export::agent::wrap(tools, &spec, &link, &path, &self.untitled);
                    // The person is asked in this chat, through the policy that routes to it.
                    let asker: crate::extensions::import::Asker = {
                        let (policy, path) = (policy.clone(), path.clone());
                        Arc::new(move |ask| policy.ask(&path, ask.title()))
                    };
                    let tools = crate::extensions::import::wrap(
                        tools,
                        &spec,
                        &path,
                        &self.untitled,
                        &data,
                        Some(asker),
                    );
                    (
                        Arc::new(
                            ExtensionBuffer::new(link, &spec.label)
                                .with_editor(spec.clone())
                                .with_file(path.clone()),
                        ),
                        Some(tools),
                        spec.save_path(&path),
                    )
                }
                PanelEditor::Preview(kind) => {
                    let tools: Arc<dyn margin_agent::tools::EditorTools> =
                        Arc::new(crate::preview::agent::NoTools);
                    (
                        Arc::new(crate::preview::agent::PreviewBuffer::new(*kind)),
                        Some(tools),
                        None,
                    )
                }
            };
        // One filter serves the agent and `margin call`, so both see the same tools and take
        // turns on the filter's lock.
        let tools: Arc<dyn margin_agent::tools::EditorTools> = match tools {
            Some(tools) => tools,
            None => margin_agent::FileChat::text_tools(&path, buffer.clone()),
        };
        let tools = Arc::new(FilteredTools::new(
            tools,
            canonical(&path).to_string_lossy().into_owned(),
        ));
        self.document_tools = Some(tools.clone());
        let setup = ActorSetup {
            path: path.clone(),
            buffer,
            tools,
            write_to,
            pool,
            options,
            updates: updates_tx,
            untitled: self.untitled.clone(),
        };
        let stop = self.stop_flag.clone();
        if let Some(hub) = AgentHub::global(cx) {
            self.actor = Some(hub.runtime().spawn(actor::run(setup, commands_rx, stop)));
        }
        if let Some(model) = start_model {
            // The actor picks it as soon as the session opens, before the first prompt.
            let _ = commands_tx.send(Command::SetModel(model.clone()));
            if let Some(models) = &mut self.models
                && models.options.iter().any(|o| o.id == model)
            {
                models.current = model;
            }
        }
        self.commands = Some(commands_tx);
        self.policy = Some(policy);
        self._tasks = vec![
            self.spawn_buffer_ops(ops_rx, window, cx),
            self.spawn_updates(updates_rx, window, cx),
        ];
        cx.notify();
    }

    fn spawn_buffer_ops(
        &self,
        mut ops: UnboundedReceiver<BufferOp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(op) = ops.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.apply_buffer_op(op, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn spawn_updates(
        &self,
        mut updates: UnboundedReceiver<Update>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(update) = updates.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.apply_update(update, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Runs one request from the agent core against the editor.
    fn apply_buffer_op(&mut self, op: BufferOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref().and_then(PanelEditor::text).cloned() else {
            return;
        };
        match op {
            BufferOp::Text(reply) => {
                let _ = reply.send(editor.read(cx).text(cx));
            }
            BufferOp::Selection(reply) => {
                let range = editor.selection(cx);
                let selection =
                    (range.start < range.end).then_some(margin_agent::Selection { range });
                let _ = reply.send(selection);
            }
            BufferOp::Replace {
                range,
                text,
                withdrawn,
                reply,
            } => {
                if withdrawn.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let current = editor.read(cx).text(cx);
                let result = apply_edit(&editor, &current, range, &text, window, cx)
                    .map(|()| editor.read(cx).text(cx));
                let _ = reply.send(result);
            }
            BufferOp::SetText {
                text,
                withdrawn,
                reply,
            } => {
                if withdrawn.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let current = editor.read(cx).text(cx);
                let result = apply_edit(&editor, &current, 0..current.len(), &text, window, cx)
                    .map(|()| editor.read(cx).text(cx));
                let _ = reply.send(result);
            }
            BufferOp::RenderPage(reply) => {
                let snapshot = editor
                    .read(cx)
                    .page()
                    .cloned()
                    .and_then(|page| page.update(cx, |page, cx| page.snapshot(cx)));
                match snapshot {
                    Some(snapshot) => cx
                        .background_spawn(async move {
                            let result = snapshot
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("the page went away")));
                            let _ = reply.send(result);
                        })
                        .detach(),
                    None => {
                        let _ = reply.send(Err(anyhow::anyhow!("this file has no rendered page")));
                    }
                }
            }
            BufferOp::Saved(text) => {
                // What is on disk now, not what the editor holds: the person
                // may have typed since the write.
                editor.update(cx, |editor, cx| editor.mark_saved(text, cx));
                cx.emit(ChatPanelEvent::FileSaved);
            }
        }
    }

    fn apply_update(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        match update {
            Update::Connecting => self.connecting = true,
            Update::Opened {
                agent,
                models,
                canceller,
                steerer,
                start,
                images,
            } => {
                self.connecting = false;
                if cx.has_global::<AgentHub>() {
                    cx.global_mut::<AgentHub>().remember_images(&agent, images);
                }
                if self.agent.as_deref() == Some(agent.as_str()) {
                    self.start_error = None;
                }
                // A warm start can finish after the person switched agents; its session
                // is dropped then, so it must not take over the panel.
                if self.agent.as_deref() != Some(agent.as_str()) {
                    cx.notify();
                    return;
                }
                self.canceller = Some(canceller);
                self.steerer = Some(steerer);
                self.start_slash_wait(cx);
                self.set_models(&agent, models, cx);
                // The turn that opened the session may already have messages waiting.
                self.steer_next(cx);
                if let margin_agent::file_chat::SessionStart::LoadFailed { .. } = start {
                    self.note_lost_session();
                }
            }
            Update::ConnectFailed { agent, reason } => {
                // A start of an agent the person has left since says nothing about this one.
                if self.agent.as_deref() == Some(agent.as_str()) {
                    self.connecting = false;
                    self.start_error = Some(self.start_failure(&reason));
                    self.slash_connect_failed(cx);
                }
            }
            Update::BackgroundDropped => {
                self.canceller = None;
                self.steerer = None;
                self.connecting = false;
                self.slash_timer = None;
                self.slash_opened_at = None;
            }
            Update::Event(event) => self.apply_event(event, cx),
            Update::Models(models) => {
                if let Some(agent) = self.agent.clone() {
                    self.set_models(&agent, models, cx);
                }
            }
            Update::TurnDone(result) => self.turn_done(result, false, cx),
            Update::OwnTurnStarted => {
                self.ctl.turn_start = self.items.len();
                self.running = true;
                self.own_turn = true;
                self.stopped_own_turn = false;
                cx.notify();
            }
            Update::OwnTurnDone(result) => self.turn_done(result, true, cx),
            Update::Stopped => {
                self.record_turn_end(control::TurnEnd::Stopped, false);
                self.running = false;
                self.connecting = false;
                self.items.push(ChatItem::Notice {
                    text: "Stopped.".into(),
                });
                cx.emit(ChatPanelEvent::TurnEnded);
                self.send_next_queued(cx);
            }
            Update::Steered {
                id,
                outcome,
                generation,
            } => self.steer_answered(id, outcome, generation, window, cx),
            Update::Undone(result) | Update::Restored(result) => {
                let finished = result.clone();
                match result {
                    Ok(entry) => {
                        self.undo_turn = None;
                        self.redo_turn = None;
                        let text = self
                            .editor
                            .as_ref()
                            .and_then(PanelEditor::text)
                            .map(|editor| editor.read(cx).text(cx));
                        match (self.pending_turn_op.take(), text) {
                            // ⇧⌘Z now puts the turn back, until the next edit.
                            (Some(TurnOp::Undo { after }), Some(text)) => {
                                self.redo_turn = Some((after, text))
                            }
                            // The turn is back; ⌘Z undoes it again.
                            (Some(TurnOp::Redo { after }), Some(_)) => {
                                self.undo_turn = Some((entry.id.clone(), after))
                            }
                            _ => {}
                        }
                        self.history_message = None;
                        self.items.push(ChatItem::Step {
                            text: step_text(&entry),
                        });
                        cx.emit(ChatPanelEvent::FileSaved);
                    }
                    Err(err) => {
                        self.pending_turn_op = None;
                        let text = format!("Can't do that: {}.", err.trim_end_matches('.'));
                        if self.history_open {
                            self.history_message = Some(text.clone());
                        }
                        self.items.push(ChatItem::Notice { text });
                    }
                }
                cx.emit(ChatPanelEvent::UndoFinished(finished));
            }
            Update::Switched => {}
            Update::Permission(request) => self.push_permission(request),
            Update::Moved(path) => {
                // An untitled tab the agent saved already follows the file, from the window.
                if self.path.as_deref().map(canonical) != Some(canonical(&path)) {
                    self.adopt_path(path.clone());
                    cx.emit(ChatPanelEvent::Moved(path));
                }
            }
            Update::SaveRequest(request) => cx.emit(ChatPanelEvent::SaveUntitled(request)),
        }
        self.follow_end();
        self.publish();
        cx.notify();
    }

    /// The chat's file is now `path`, which the chat's session already moved to: routes, queue
    /// file and name follow. Messages waiting in the queue stay queued, and the turn goes on.
    pub fn adopt_path(&mut self, path: PathBuf) {
        if let (Some(policy), Some(old), Some(tx)) = (&self.policy, &self.path, &self.updates_tx) {
            policy.unregister(old, tx);
            policy.register(&path, tx);
        }
        // The queue file follows the chat to its new file.
        let drafts = std::mem::take(&mut self.queue);
        self.save_queue();
        self.queue = drafts;
        self.file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();
        self.path = Some(path);
        self.save_queue();
        // "As opened" was the other file's content; there is no opened version of this one.
        self.opened = None;
    }

    /// The agent could not load its saved session: say so once, after its old messages. The saved
    /// chat has the line before the message that opened the session, so it goes before it here.
    fn note_lost_session(&mut self) {
        let at = if self.running {
            self.items
                .iter()
                .rposition(|i| matches!(i, ChatItem::User { .. }))
                .unwrap_or(self.items.len())
        } else {
            self.items.len()
        };
        let already = at > 0
            && matches!(
                self.items.get(at - 1),
                Some(ChatItem::Notice { text }) if text == LOST_SESSION_TEXT
            );
        if !already {
            self.items.insert(
                at,
                ChatItem::Notice {
                    text: LOST_SESSION_TEXT.into(),
                },
            );
        }
    }

    fn set_models(&mut self, agent: &str, models: Option<ModelSelector>, cx: &mut Context<Self>) {
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>()
                .remember_models(agent, models.clone());
        }
        if let Some(mut models) = models {
            if let Some(picked) = self.picked_model.clone() {
                if models.current == picked {
                    self.picked_model = None;
                } else if models.options.iter().any(|o| o.id == picked) {
                    models.current = picked;
                } else {
                    // The agent does not offer the model any more: say so, and use its own.
                    let name = |id: &str| {
                        self.models
                            .iter()
                            .flat_map(|m| &m.options)
                            .find(|o| o.id == id)
                            .map_or_else(|| id.to_string(), |o| o.name.clone())
                    };
                    let text = format!(
                        "The model {} is not offered any more. Using {}.",
                        name(&picked),
                        models
                            .options
                            .iter()
                            .find(|o| o.id == models.current)
                            .map_or(models.current.as_str(), |o| o.name.as_str()),
                    );
                    self.items.push(ChatItem::Notice { text });
                    self.picked_model = None;
                    if let Some(commands) = &self.commands {
                        let _ = commands.send(Command::ForgetModel);
                    }
                }
            }
            self.models = Some(models);
            self.models_arrived(cx);
        }
        cx.notify();
    }

    /// Folds a session event into the transcript, the same way T3a's
    /// `ChatRecord::apply` folds it into the saved one.
    fn apply_event(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::AgentMessage { text } => {
                match self.items.last_mut() {
                    Some(ChatItem::Agent { text: last }) => last.push_str(&text),
                    _ => self.items.push(ChatItem::Agent { text }),
                }
                self.text_grew(cx);
            }
            SessionEvent::AgentThought { text } => match self.items.last_mut() {
                Some(ChatItem::Thought { text: last, .. }) => last.push_str(&text),
                _ => self.items.push(ChatItem::Thought { text, open: false }),
            },
            SessionEvent::ToolCall {
                id,
                title,
                kind,
                status,
                input,
                output,
            } => self.items.push(ChatItem::Tool {
                class: tools::classify(&kind, &title, input.as_deref()),
                id,
                title,
                kind,
                status,
                input,
                output,
                open: false,
            }),
            SessionEvent::ToolCallUpdate {
                id,
                title,
                status,
                kind,
                input,
                output,
            } => {
                for item in self.items.iter_mut().rev() {
                    if let ChatItem::Tool {
                        id: item_id,
                        title: item_title,
                        status: item_status,
                        kind: item_kind,
                        input: item_input,
                        output: item_output,
                        class: item_class,
                        ..
                    } = item
                        && *item_id == id
                    {
                        if let Some(t) = title {
                            *item_title = t;
                        }
                        if let Some(s) = status {
                            *item_status = s;
                        }
                        if let Some(k) = kind {
                            *item_kind = k;
                        }
                        if input.is_some() {
                            *item_input = input;
                        }
                        if output.is_some() {
                            *item_output = output;
                        }
                        *item_class =
                            tools::classify(item_kind, item_title, item_input.as_deref());
                        break;
                    }
                }
            }
            SessionEvent::Plan { entries } => match self.items.last_mut() {
                Some(ChatItem::Plan { entries: last }) => *last = entries,
                _ => self.items.push(ChatItem::Plan { entries }),
            },
            SessionEvent::Commands { commands } => {
                if let (Some(agent), Some(path)) = (self.agent.clone(), self.path.clone())
                    && cx.has_global::<AgentHub>()
                {
                    let folder = path.parent().map(PathBuf::from).unwrap_or(path);
                    cx.global_mut::<AgentHub>()
                        .remember_commands(&agent, &folder, commands.clone());
                }
                self.agent_commands = Some(commands);
                self.commands_saved = false;
                self.update_slash(cx);
            }
            SessionEvent::Models { models } => {
                if let Some(agent) = self.agent.clone() {
                    self.set_models(&agent, models, cx);
                }
            }
            SessionEvent::Notice { text } => self.items.push(ChatItem::Notice { text }),
            SessionEvent::ExternalChangeConflict => self.items.push(ChatItem::Notice {
                text: "The file also changed on disk during the turn. Margin kept its own version, and the version on disk is in the history.".into(),
            }),
            SessionEvent::HistoryRecorded { entry } => {
                let item = self.item_for_entry(&entry, cx);
                self.items.push(item);
            }
            SessionEvent::Saved { .. } => {
                // A text editor reports the save through its buffer; an extension editor's
                // buffer talks to its process, so the window hears it here.
                if matches!(self.editor, Some(PanelEditor::Extension(_))) {
                    cx.emit(ChatPanelEvent::FileSaved);
                }
            }
            // The message left the queue when the agent took it; the transcript shows it where
            // the turn received it.
            SessionEvent::UserSteered {
                text,
                context,
                quote,
                attachments,
                sender,
            } => self.items.push(ChatItem::User {
                text,
                context: context.filter(|l| !l.is_empty()),
                quote,
                attachments,
                sender,
            }),
            SessionEvent::PermissionDecided { .. }
            | SessionEvent::UserMessage { .. }
            | SessionEvent::Mode { .. }
            | SessionEvent::DocumentChanged { .. } => {}
        }
    }

    /// The Edited card for an agent change, with what changed worked out from
    /// the step's snapshot and the editor's text now.
    fn item_for_entry(&self, entry: &HistoryEntry, cx: &App) -> ChatItem {
        if !(entry.is_agent() && entry.kind == EntryKind::Change) {
            return ChatItem::Step {
                text: step_text(entry),
            };
        }
        let change = (|| {
            let hub = AgentHub::global(cx)?;
            let path = self.path.as_ref()?;
            let before = History::open(hub.data(), &canonical(path))
                .ok()?
                .mark(&entry.id)
                .ok()?;
            let after = self.editor.as_ref()?.text()?.read(cx).text(cx);
            Some(describe_change(&String::from_utf8_lossy(&before), &after))
        })();
        ChatItem::Edited {
            entry_id: entry.id.clone(),
            summary: entry.summary.clone(),
            bytes: entry.bytes_after,
            change,
        }
    }

    /// What the menus say when the agent did not start. The actor builds the sentence from the
    /// pool's error with [`crate::agents::failure_sentence`], and the pool has logged the rest.
    fn start_failure(&self, sentence: &str) -> String {
        sentence.trim().to_string()
    }

    /// Starts the agent and opens its session without a prompt, so its models, commands and
    /// image support arrive before the first message. Does nothing while a session is open or
    /// a start runs, and costs no tokens. A start that failed starts again.
    pub(crate) fn start_in_background(&mut self, cx: &mut Context<Self>) {
        if self.canceller.is_some() || self.connecting || self.running {
            return;
        }
        let (Some(commands), Some(agent)) = (self.commands.clone(), self.agent.clone()) else {
            return;
        };
        if !self.has_usable_agent(cx) {
            return;
        }
        self.start_error = None;
        self.connecting = true;
        let _ = commands.send(Command::Connect { agent });
        cx.notify();
    }

    /// Takes the lists another chat saved for this chat's agent, while this chat has no
    /// session of its own to report them.
    fn take_saved_lists(&mut self, cx: &mut Context<Self>) {
        if self.canceller.is_some() {
            return;
        }
        let Some(agent) = self.agent.clone() else {
            return;
        };
        let Some(hub) = AgentHub::global(cx) else {
            return;
        };
        let models = hub.models_for(&agent).cloned();
        let commands = hub.commands_for(&agent).map(<[AgentCommand]>::to_vec);
        let mut changed = false;
        if let Some(mut new) = models {
            if let Some(old) = &self.models {
                if old
                    .options
                    .iter()
                    .map(|o| &o.id)
                    .ne(new.options.iter().map(|o| &o.id))
                {
                    // The person's pick stays when the new list still offers it.
                    if new.options.iter().any(|o| o.id == old.current) {
                        new.current = old.current.clone();
                    }
                    self.models = Some(new);
                    changed = true;
                }
            } else {
                self.models = Some(new);
                changed = true;
            }
        }
        if (self.commands_saved || self.agent_commands.is_none())
            && let Some(list) = commands
            && self.agent_commands.as_ref() != Some(&list)
        {
            self.agent_commands = Some(list);
            self.commands_saved = true;
            self.update_slash(cx);
            changed = true;
        }
        if changed {
            self.models_arrived(cx);
            cx.notify();
        }
    }

    fn plain_error(&self, err: &str, cx: &App) -> String {
        let name = self
            .agent
            .as_deref()
            .map(|a| AgentHub::global(cx).map_or(a.to_string(), |h| h.agent_name(a)))
            .unwrap_or_else(|| "The agent".into());
        format!("{name} stopped with an error: {err}")
    }

    fn push_permission(&mut self, request: PermissionRequest) {
        let PermissionRequest { title, kind, reply } = request;
        let title = match kind.as_str() {
            "execute" => format!("Run {title}"),
            _ => title,
        };
        self.items.push(ChatItem::Permission {
            id: control::next_request_id(),
            title,
            kind,
            state: PermissionState::Pending(Some(reply)),
        });
    }

    /// Answers the permission request in row `ix`.
    pub fn answer_permission(&mut self, ix: usize, allow: bool, cx: &mut Context<Self>) {
        if let Some(ChatItem::Permission { state, .. }) = self.items.get_mut(ix)
            && let PermissionState::Pending(reply) = state
        {
            if let Some(reply) = reply.take() {
                let _ = reply.send(if allow {
                    Decision::Allow
                } else {
                    Decision::Reject
                });
            }
            *state = if allow {
                PermissionState::Allowed
            } else {
                PermissionState::Denied
            };
        }
        self.steer_next(cx);
        self.publish();
        cx.notify();
    }

    /// A turn ended: the person's prompt, or one the agent started on its own (`own`).
    fn turn_done(
        &mut self,
        result: Result<margin_agent::TurnOutcome, String>,
        own: bool,
        cx: &mut Context<Self>,
    ) {
        let failed = result.is_err();
        let end = match &result {
            Err(_) => control::TurnEnd::Failed,
            Ok(outcome) if outcome.stop_reason == "cancelled" || (own && self.stopped_own_turn) => {
                control::TurnEnd::Stopped
            }
            Ok(_) => control::TurnEnd::Done,
        };
        self.record_turn_end(end, result.as_ref().is_ok_and(|o| o.changed));
        // The turn may have created or moved files that code spans name.
        self.link_cache.borrow_mut().clear();
        self.running = false;
        self.own_turn = false;
        self.connecting = false;
        // A permission asked in the agent's own turn is still open when that turn goes quiet.
        if !own {
            self.cancel_pending_permissions();
        }
        cx.emit(ChatPanelEvent::TurnEnded);
        match result {
            Ok(outcome) => {
                if let (Some(entry), Some(editor)) = (
                    outcome.entry,
                    self.editor.as_ref().and_then(PanelEditor::text),
                ) {
                    self.undo_turn = Some((entry.id, editor.read(cx).text(cx)));
                    self.redo_turn = None;
                }
                if outcome.stop_reason == "cancelled" || (own && self.stopped_own_turn) {
                    self.items.push(ChatItem::Notice {
                        text: "Stopped.".into(),
                    });
                }
            }
            Err(err) => self.items.push(ChatItem::Error {
                text: self.plain_error(&err, cx),
            }),
        }
        self.steer_failed = false;
        // A turn that ended with an error sends nothing more until the person resumes.
        self.paused = failed;
        self.stopped_own_turn = false;
        self.send_next_queued(cx);
    }

    fn cancel_pending_permissions(&mut self) {
        for item in &mut self.items {
            if let ChatItem::Permission { state, .. } = item
                && let PermissionState::Pending(reply) = state
            {
                if let Some(reply) = reply.take() {
                    let _ = reply.send(Decision::Cancel);
                }
                *state = PermissionState::Cancelled;
            }
        }
    }

    /// Stops the chat's tokio side: cancels a running turn, so the agent
    /// writes nothing more, aborts the task, and stops permission routing.
    fn detach(&mut self) {
        self.save_queue();
        if self.running
            && let Some(canceller) = &self.canceller
            && let Err(err) = canceller.cancel()
        {
            log::warn!("cannot cancel the turn: {err:#}");
        }
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(actor) = self.actor.take() {
            actor.abort();
        }
        self.cancel_pending_permissions();
        if let (Some(policy), Some(path), Some(tx)) = (&self.policy, &self.path, &self.updates_tx) {
            policy.unregister(path, tx);
        }
        self.commands = None;
        self.canceller = None;
        self.steerer = None;
        self.queue.clear();
        self.steering_id = None;
        self.steer_failed = false;
        self.paused = false;
        self.updates_tx = None;
        self.stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    }

    /// Recomputes the selection chip when the editor's selection changed.
    fn refresh_selection(&mut self, cx: &mut Context<Self>) {
        let editor = match &self.editor {
            Some(PanelEditor::Text(editor)) => editor,
            Some(PanelEditor::Extension(view)) => {
                let chip = view.read(cx).selection().map(|s| SelectionChip {
                    range: 0..0,
                    label: s.label.clone(),
                    address: Some(s.address.clone()),
                    about: None,
                });
                if chip != self.selection {
                    self.selection = chip;
                    cx.notify();
                }
                return;
            }
            Some(PanelEditor::Preview(_)) | None => return,
        };
        if let Some(element) = editor.read(cx).element_selection(cx) {
            let chip = SelectionChip {
                range: element.range.clone().unwrap_or(0..0),
                label: element.label.clone(),
                address: element.address.clone(),
                about: element.about.clone(),
            };
            if Some(&chip) != self.selection.as_ref() {
                self.selection = Some(chip);
                cx.notify();
            }
            return;
        }
        let state = editor.read(cx).state().read(cx);
        let range = state.selected_range();
        if self
            .selection
            .as_ref()
            .is_some_and(|s| s.range == range && s.address.is_none())
        {
            return;
        }
        let chip = (range.start < range.end).then(|| {
            let rope = state.text();
            let first = rope.offset_to_point(range.start).row + 1;
            let mut end = range.end;
            // A selection that ends at the start of a line does not take it.
            if end > range.start && rope.offset_to_point(end).column == 0 {
                end -= 1;
            }
            let last = (rope.offset_to_point(end).row + 1).max(first);
            let label = if first == last {
                format!("Line {first}")
            } else {
                format!("Lines {first}\u{2013}{last}")
            };
            SelectionChip {
                range: range.clone(),
                label,
                address: None,
                about: None,
            }
        });
        if chip != self.selection {
            self.selection = chip;
            cx.notify();
        }
    }

    pub fn dismiss_selection(&mut self, cx: &mut Context<Self>) {
        self.dismissed = self.selection.clone();
        cx.notify();
    }

    /// The composer's text field, for tests and captures.
    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }

    /// The attachments waiting in the composer.
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Whether the chat's agent takes images: `None` until one of its sessions said.
    pub fn agent_takes_images(&self, cx: &App) -> Option<bool> {
        let agent = self.agent.as_deref()?;
        AgentHub::global(cx)?.takes_images(agent)
    }

    /// Adds files as attachments: from the paperclip, a drop or a paste.
    /// Folders are skipped. Attaching never changes the chat's own file.
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths.into_iter().filter(|p| p.is_file()) {
            if !self.attachments.iter().any(|a| a.path == path) {
                self.attachments.push(Attachment::file(&path));
            }
        }
        self.learn_image_support(cx);
        cx.notify();
    }

    /// Keeps a pasted image with the chat, under Margin's data folder, and
    /// attaches it as a Screenshot. A picture in a format the agent does not take (TIFF,
    /// BMP) is converted to PNG on the way.
    pub fn attach_image(&mut self, image: &gpui::Image, cx: &mut Context<Self>) {
        if let Err(text) = self.try_attach_image(image, cx) {
            self.items.push(ChatItem::Error { text: text.into() });
        }
        cx.notify();
    }

    /// `attach_image` without the error line, which the caller pushes: one paste pushes one.
    fn try_attach_image(
        &mut self,
        image: &gpui::Image,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        // core-names: allow chat attachment image formats
        let (name, ext, convert) = match image.format {
            gpui::ImageFormat::Png => ("Screenshot", "png", None),
            gpui::ImageFormat::Jpeg => ("Screenshot", "jpg", None),
            gpui::ImageFormat::Gif => ("Screenshot", "gif", None),
            gpui::ImageFormat::Webp => ("Screenshot", "webp", None),
            gpui::ImageFormat::Svg => ("Pasted SVG", "svg", None),
            other => ("Screenshot", "png", Some(other)),
        };
        // core-names: end
        let job = AttachJob {
            stem: "screenshot",
            ext,
            chip: name,
            noun: "image",
            bytes: image.bytes.clone(),
            convert,
        };
        if self.attach_bytes(job, None, cx) {
            Ok(())
        } else {
            Err("Save the file first. Pasted images are kept with its chat.")
        }
    }

    /// Writes `job` into the chat's attachments folder off the GPUI thread and attaches the
    /// file when the write ends. Returns false, doing nothing, when the chat has no file on
    /// disk to keep it with. When the write fails and `fallback` holds a draft, the first
    /// 64 KB of it goes into the composer instead.
    fn attach_bytes(
        &mut self,
        job: AttachJob,
        fallback: Option<(String, &mut Window)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(path), Some(hub)) = (self.path.as_ref(), AgentHub::global(cx)) else {
            return false;
        };
        let dir = attachments_dir(hub.data(), &canonical(path));
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let file = dir.join(format!("{}-{stamp:x}.{}", job.stem, job.ext));
        let AttachJob {
            chip,
            noun,
            bytes,
            convert,
            ..
        } = job;
        // A Retina screenshot or a pasted SVG is several MB: convert and write it off the
        // GPUI thread.
        let write = cx.background_executor().spawn({
            let file = file.clone();
            async move {
                let bytes = match convert {
                    Some(format) => paste::to_png(&bytes, format).map_err(|reason| {
                        format!("Margin could not read the pasted picture: {reason}.")
                    })?,
                    None => bytes,
                };
                std::fs::create_dir_all(&dir)
                    .and_then(|()| std::fs::write(&file, bytes))
                    .map_err(|err| format!("Margin could not keep the pasted {noun}: {err}."))
            }
        });
        let name = chip.to_string();
        match fallback {
            None => cx
                .spawn(async move |this, cx| {
                    let saved = write.await;
                    this.update(cx, |this, cx| {
                        this.finish_attach(saved, file, name, None, cx)
                    })
                    .ok();
                })
                .detach(),
            Some((draft, window)) => cx
                .spawn_in(window, async move |this, cx| {
                    let saved = write.await;
                    this.update_in(cx, |this, window, cx| {
                        let failed = saved.is_err().then_some((draft, window));
                        this.finish_attach(saved, file, name, failed, cx)
                    })
                    .ok();
                })
                .detach(),
        }
        true
    }

    /// The end of `attach_bytes`: attaches the written file, or says why it could not.
    fn finish_attach(
        &mut self,
        saved: Result<(), String>,
        file: PathBuf,
        name: String,
        failed_draft: Option<(String, &mut Window)>,
        cx: &mut Context<Self>,
    ) {
        match saved {
            Ok(()) => {
                let mut attachment = Attachment::file(&file);
                attachment.name = name;
                self.attachments.push(attachment);
                self.learn_image_support(cx);
            }
            Err(text) => {
                self.items.push(ChatItem::Error { text });
                if let Some((draft, window)) = failed_draft {
                    self.keep_first_of_draft(&draft, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Puts the first 64 KB of `draft` in the composer and says so once.
    fn keep_first_of_draft(&mut self, draft: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_composer(paste::bound_draft(draft).to_string(), window, cx);
        self.items.push(ChatItem::Error {
            text: "Margin kept the first 64 KB of the draft.".into(),
        });
    }

    /// Takes a paste the composer would otherwise insert as text: images become
    /// Screenshot attachments, copied files become file attachments, and a text over the
    /// limits becomes a file attachment too.
    pub fn paste(&mut self, item: &gpui::ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut taken = false;
        let mut error: Option<&'static str> = None;
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(image) => {
                    if let Err(text) = self.try_attach_image(image, cx) {
                        error.get_or_insert(text);
                    }
                    taken = true;
                }
                gpui::ClipboardEntry::ExternalPaths(paths) => {
                    self.attach_paths(paths.paths().to_vec(), cx);
                    taken = true;
                }
                _ => {}
            }
        }
        if !taken {
            let text = item.entries().iter().find_map(|entry| match entry {
                gpui::ClipboardEntry::String(s) => Some(s.text()),
                _ => None,
            });
            if let Some(text) = text.filter(|t| paste::exceeds_paste_limits(t)) {
                taken = true;
                let (chip, ext) = if paste::is_svg(text) {
                    // core-names: allow chat attachment text formats
                    ("Pasted SVG", "svg")
                    // core-names: end
                } else {
                    ("Pasted text", "txt")
                };
                let job = AttachJob {
                    stem: "pasted",
                    ext,
                    chip,
                    noun: "text",
                    bytes: text.clone().into_bytes(),
                    convert: None,
                };
                if !self.attach_bytes(job, None, cx) {
                    error.get_or_insert(
                        "Save the file first. Long pasted text is kept with its chat.",
                    );
                }
            }
        }
        if let Some(text) = error {
            self.items.push(ChatItem::Error { text: text.into() });
            cx.notify();
        }
        taken
    }

    pub fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.attachments.len() {
            self.attachments.remove(ix);
        }
        cx.notify();
    }

    /// The paperclip: the macOS Open panel, for one or more files.
    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let result = picked.await;
            crate::dialogs::log_failure(&result);
            if let Ok(Ok(Some(paths))) = result {
                this.update(cx, |this, cx| this.attach_paths(paths, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// With an image attached and the agent's image support not known yet,
    /// starts the agent, so the chip can warn before the person sends.
    pub(crate) fn learn_image_support(&mut self, cx: &mut Context<Self>) {
        let has_image = self.attachments.iter().any(|a| a.image.is_some());
        if !has_image || self.agent_takes_images(cx).is_some() {
            return;
        }
        self.start_in_background(cx);
    }

    /// Puts `text` in the composer, as if the person typed it. A text over 64 KB goes to a
    /// "Pasted text" attachment instead and the composer keeps what it held.
    pub fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_composer_text(text.to_string(), window, cx);
    }

    /// `set_draft` for text from outside the composer: a saved queue, a message put back.
    fn set_composer_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.len() > paste::DRAFT_LIMIT {
            let draft = text.clone();
            self.divert_draft(text, draft, window, cx);
            return;
        }
        self.fill_composer(text, window, cx);
    }

    /// Attaches `text`, which is too long for the composer, as a "Pasted text" file. With no
    /// file on disk to keep it with, or when the write fails, the first 64 KB of `fallback`
    /// goes into the composer instead.
    fn divert_draft(
        &mut self,
        text: String,
        fallback: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = AttachJob {
            stem: "pasted",
            ext: "txt",
            chip: "Pasted text",
            noun: "text",
            bytes: text.into_bytes(),
            convert: None,
        };
        if !self.attach_bytes(job, Some((fallback.clone(), window)), cx) {
            self.keep_first_of_draft(&fallback, window, cx);
        }
        cx.notify();
    }

    /// Replaces the composer's text without typing, with the caret at the end, and checks the
    /// `/` menu's open rule, which only typing would otherwise do.
    fn fill_composer(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.len();
        self.composer.update(cx, |composer, cx| {
            composer.set_value(text, window, cx);
            composer.set_selected_range(end..end, cx);
        });
        self.update_slash(cx);
        cx.notify();
    }

    pub fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
    }

    /// Sends the composer's text as a prompt.
    /// Whether the composer holds something to send: text or an attachment.
    pub fn has_message(&self, cx: &App) -> bool {
        !self.attachments.is_empty() || !self.composer.read(cx).value().trim().is_empty()
    }

    /// Sends the composer's message. While a turn runs it goes into that turn when the agent
    /// takes steering, and otherwise waits in the queue for the turn to end.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if !self.has_message(cx) {
            return;
        }
        if self.commands.is_none() {
            self.items.push(ChatItem::Error {
                text: if self.path.is_none() {
                    "Save the file first. Its chat starts once it has a place on disk.".into()
                } else {
                    "This file has no text editor, so the agent has nothing to edit yet.".into()
                },
            });
            cx.notify();
            return;
        }
        if self.agent.is_none() || !self.has_usable_agent(cx) {
            // The set-up message under the transcript already says what to do.
            return;
        }
        // The selection, the quote and the attachments of this moment stay with the message,
        // however long it waits.
        let chip = self.selection_chip().cloned();
        let context = chip.as_ref().and_then(|chip| match self.editor.as_ref()? {
            PanelEditor::Text(editor) => {
                let text = editor.read(cx).text(cx);
                if let Some(about) = &chip.about {
                    return Some(about_context(&chip.label, about, &text, chip.range.clone()));
                }
                match &chip.address {
                    Some(selector) => Some(element_context(
                        &self.file_name,
                        &text,
                        &chip.label,
                        selector,
                        chip.range.clone(),
                    )),
                    None => PromptContext::selection(&self.file_name, &text, chip.range.clone()),
                }
            }
            PanelEditor::Extension(view) => {
                let view = view.read(cx);
                let selection = view.selection()?;
                Some(extension_context(
                    &self.file_name,
                    &view.editor().label,
                    Some(selection),
                ))
            }
            PanelEditor::Preview(_) => None,
        });
        // An extension tab always tells the agent how to change the file, selection or not.
        let context = match (context, self.editor.as_ref()) {
            (None, Some(PanelEditor::Extension(view))) => Some(extension_context(
                &self.file_name,
                &view.read(cx).editor().label,
                None,
            )),
            (context, _) => context,
        };
        let context = match self.quote.clone() {
            Some(quote) => Some(PromptContext::with_quote(context, &quote)),
            None => context,
        };
        // A command goes out as the one text block `/name args`: the agent runs it as a command
        // only then. The selection, quote and attachments stay in the composer for the next
        // message.
        let is_command = self.is_command(&text);
        let (context, attachments) = if is_command {
            (None, Vec::new())
        } else {
            (context, self.attachments.clone())
        };
        self.next_message_id += 1;
        let message = QueuedMessage {
            id: self.next_message_id,
            text,
            context_label: context
                .as_ref()
                .map(|c| c.label.clone())
                .filter(|l| !l.is_empty()),
            context,
            attachments,
        };
        if self.send_message(message, cx).is_none() {
            // The composer keeps the message.
            return;
        }
        if !is_command {
            self.attachments.clear();
            self.quote = None;
        }
        self.composer
            .update(cx, |composer, cx| composer.clean(window, cx));
        self.slash = None;
        self.slash_dismissed = None;
        cx.notify();
    }

    /// Sends `message` as a prompt, starting a turn. Returns whether it went out.
    fn dispatch(&mut self, message: &QueuedMessage, cx: &mut Context<Self>) -> bool {
        let Some(commands) = self.commands.clone() else {
            return false;
        };
        let Some(agent) = self.agent.clone().filter(|_| self.has_usable_agent(cx)) else {
            return false;
        };
        self.ctl.turn_start = self.items.len();
        self.items.push(ChatItem::User {
            text: message.text.clone(),
            context: message.context_label.clone(),
            quote: message.context.as_ref().and_then(|c| c.quote.clone()),
            attachments: message.attachments.clone(),
            sender: message.context.as_ref().and_then(|c| c.sender.clone()),
        });
        // A Stop pressed earlier does not apply to this message.
        self.stop_flag
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.steer_failed = false;
        if commands
            .send(Command::Prompt {
                text: message.text.clone(),
                context: message.context.clone(),
                attachments: message.attachments.clone(),
                agent,
                as_command: self.is_command(&message.text),
            })
            .is_err()
        {
            self.items.push(ChatItem::Error {
                text: "The chat stopped working. Close and reopen the file to start it again."
                    .into(),
            });
            cx.notify();
            return false;
        }
        self.running = true;
        self.undo_turn = None;
        self.redo_turn = None;
        true
    }

    /// Sends the next queued message as its own turn, when no turn runs, no steer is in flight
    /// and the queue is not paused after an error.
    fn send_next_queued(&mut self, cx: &mut Context<Self>) {
        if self.running || self.paused || self.steering_id.is_some() {
            return;
        }
        let Some(message) = self.queue.front().cloned() else {
            return;
        };
        if self.dispatch(&message, cx) {
            self.queue.pop_front();
            self.save_queue();
            self.follow_end();
        }
        cx.notify();
    }

    /// Sends the front queued message into the running turn, when the agent takes steering.
    /// Waits while another steer is in flight, after the agent refused one this turn, and while
    /// a permission request is open.
    fn steer_next(&mut self, cx: &mut Context<Self>) {
        let (true, Some(steerer), Some(updates)) =
            (self.running, self.steerer.clone(), self.updates_tx.clone())
        else {
            return;
        };
        if !steerer.supported()
            || self.steering_id.is_some()
            || self.steer_failed
            || self.permission_pending()
        {
            return;
        }
        let Some(message) = self.queue.front().cloned() else {
            return;
        };
        // A command runs only as a prompt of its own, so it waits for the turn to end.
        if self.is_command(&message.text) {
            return;
        }
        let Some(hub) = AgentHub::global(cx) else {
            return;
        };
        self.steering_id = Some(message.id);
        let generation = self.generation;
        hub.runtime().spawn(async move {
            let outcome = steerer
                .steer(
                    &message.text,
                    message.context.as_ref(),
                    &message.attachments,
                )
                .await;
            let _ = updates.unbounded_send(Update::Steered {
                id: message.id,
                outcome,
                generation,
            });
        });
        cx.notify();
    }

    /// The agent answered a steered message.
    fn steer_answered(
        &mut self,
        id: u64,
        outcome: SteerOutcome,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.steering_id == Some(id) {
            self.steering_id = None;
        }
        let Some(pos) = self.queue.iter().position(|m| m.id == id) else {
            return;
        };
        let delivered = outcome == SteerOutcome::Delivered;
        if delivered {
            // The transcript row came with the turn's events, where the agent took it.
            self.queue.remove(pos);
        } else if generation != self.generation {
            // Stop came first: the message goes back to the composer with the others.
            if let Some(message) = self.queue.remove(pos) {
                self.restore_to_composer(vec![message.draft()], window, cx);
            }
        } else {
            // It keeps its place at the front, and the rest wait behind it until the turn ends.
            if let SteerOutcome::Failed(reason) = &outcome {
                log::warn!("the agent refused a steered message: {reason}");
            }
            self.steer_failed = true;
        }
        self.save_queue();
        if self.running {
            self.steer_next(cx);
        } else {
            self.send_next_queued(cx);
        }
        cx.notify();
    }

    fn permission_pending(&self) -> bool {
        self.items.iter().any(|item| {
            matches!(
                item,
                ChatItem::Permission {
                    state: PermissionState::Pending(_),
                    ..
                }
            )
        })
    }

    /// The messages waiting for the turn to end.
    pub fn queued(&self) -> &VecDeque<QueuedMessage> {
        &self.queue
    }

    /// Whether the queue waits for Resume after an error.
    pub fn queue_paused(&self) -> bool {
        self.paused && !self.queue.is_empty()
    }

    /// Whether queued messages show that they wait for a permission answer.
    pub fn queue_waits_for_permission(&self) -> bool {
        self.permission_pending() && self.steerer.as_ref().is_some_and(Steerer::supported)
    }

    /// Whether a steer is in flight for queued message `id`.
    pub fn is_being_steered(&self, id: u64) -> bool {
        self.steering_id == Some(id)
    }

    /// Takes a queued message back into the composer to change it.
    pub fn edit_queued(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.steering_id == Some(id) {
            return;
        }
        if let Some(pos) = self.queue.iter().position(|m| m.id == id)
            && let Some(message) = self.queue.remove(pos)
        {
            self.save_queue();
            self.restore_to_composer(vec![message.draft()], window, cx);
        }
        cx.notify();
    }

    /// Drops a queued message.
    pub fn remove_queued(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.steering_id == Some(id) {
            return;
        }
        self.queue.retain(|m| m.id != id);
        self.save_queue();
        cx.notify();
    }

    /// After an error: sends the next queued message.
    pub fn resume_queue(&mut self, cx: &mut Context<Self>) {
        self.paused = false;
        self.send_next_queued(cx);
        cx.notify();
    }

    /// Puts messages back in the composer after the text already there, separated by a blank
    /// line, and their attachments with the ones already attached.
    fn restore_to_composer(
        &mut self,
        drafts: Vec<QueuedDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drafts.is_empty() {
            return;
        }
        let existing = self.composer.read(cx).value().trim_end().to_string();
        let mut parts = Vec::new();
        for draft in drafts {
            let mut text = draft.text;
            if let Some(quote) = draft.quote {
                if self.quote.is_none() {
                    self.quote = Some(quote);
                } else {
                    text = format!("{}\n{text}", quote::quoted_lines(&quote));
                }
            }
            if !text.is_empty() {
                parts.push(text);
            }
            for attachment in draft.attachments {
                if !self.attachments.iter().any(|a| a.path == attachment.path) {
                    self.attachments.push(attachment);
                }
            }
        }
        let incoming = parts.join("\n\n");
        let text = if existing.is_empty() {
            incoming.clone()
        } else if incoming.is_empty() {
            existing
        } else {
            format!("{existing}\n\n{incoming}")
        };
        if text.len() > paste::DRAFT_LIMIT {
            // The composer keeps what it held; the messages become one attachment.
            self.divert_draft(incoming, text, window, cx);
        } else {
            self.fill_composer(text, window, cx);
        }
    }

    /// Writes the queue to its file, so a restart brings it back. An empty queue deletes it.
    fn save_queue(&self) {
        let (Some(data), Some(path)) = (&self.data, &self.path) else {
            return;
        };
        let drafts: Vec<QueuedDraft> = self.queue.iter().map(QueuedMessage::draft).collect();
        if let Err(err) = ChatStore::new(data).save_queue(&canonical(path), &drafts) {
            log::warn!("cannot save the queued messages: {err:#}");
        }
    }

    /// Adds a one-line notice to the transcript, for example after a save moved the file.
    pub fn push_notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.items.push(ChatItem::Notice { text });
        self.follow_end();
        cx.notify();
    }

    /// Whether the transcript shows its last row, or does not overflow.
    fn at_end(&self) -> bool {
        self.scroll.offset().y <= -self.scroll.max_offset().y + gpui::px(1.)
    }

    /// Scrolls to the end, but only while the reader has not scrolled up.
    fn follow_end(&mut self) {
        if self.follow {
            self.scroll.scroll_to_bottom();
        }
    }

    /// The Jump to end button: show the end and follow new output again.
    fn jump_to_end(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Stops the running turn. Messages that were not delivered go back to the composer and
    /// nothing more is sent.
    pub fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // While the agent is still starting there is no session to cancel;
        // the tokio side checks this flag before it sends the prompt.
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.generation += 1;
        // A message whose steer is in flight may have been delivered; its answer decides.
        let (in_flight, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue)
            .into_iter()
            .partition(|m| self.steering_id == Some(m.id));
        self.queue = in_flight.into();
        self.save_queue();
        self.restore_to_composer(rest.iter().map(QueuedMessage::draft).collect(), window, cx);
        if let Some(canceller) = &self.canceller
            && let Err(err) = canceller.cancel()
        {
            log::warn!("cannot stop the turn: {err:#}");
        }
        if self.own_turn {
            self.stopped_own_turn = true;
        }
        self.cancel_pending_permissions();
        self.publish();
        cx.notify();
    }

    /// Undoes history entry `id`, or the newest undoable step.
    pub fn undo(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.running {
            self.history_message = Some("Wait for the turn to end, then undo.".into());
            cx.notify();
            return;
        }
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Undo(id));
        }
        cx.notify();
    }

    /// ⌘Z right after an agent turn: undo that turn when the editor has had
    /// no edit since. Returns whether it did.
    pub fn undo_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.can_undo_turn(cx) || self.commands.is_none() {
            return false;
        }
        let Some((id, after)) = self.undo_turn.take() else {
            return false;
        };
        self.pending_turn_op = Some(TurnOp::Undo { after });
        self.undo(Some(id), cx);
        true
    }

    /// Whether ⌘Z would undo the last agent turn: right after it, with no edit since.
    pub fn can_undo_turn(&self, cx: &App) -> bool {
        self.turn_text_is(self.undo_turn.as_ref().map(|(_, after)| after), cx)
    }

    /// Whether ⇧⌘Z would put back the turn ⌘Z just undid: with no edit since.
    pub fn can_redo_turn(&self, cx: &App) -> bool {
        self.turn_text_is(self.redo_turn.as_ref().map(|(_, undone)| undone), cx)
    }

    fn turn_text_is(&self, expected: Option<&String>, cx: &App) -> bool {
        let (Some(expected), Some(editor)) =
            (expected, self.editor.as_ref().and_then(PanelEditor::text))
        else {
            return false;
        };
        !self.running && self.pending_turn_op.is_none() && editor.read(cx).text(cx) == *expected
    }

    /// ⇧⌘Z right after ⌘Z undid a turn: put the turn's text back, as a step of its own.
    /// Returns whether it did.
    pub fn redo_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(commands) = &self.commands else {
            return false;
        };
        if !self.can_redo_turn(cx) {
            return false;
        }
        let Some((after, _)) = self.redo_turn.take() else {
            return false;
        };
        let _ = commands.send(Command::Restore {
            bytes: after.clone().into_bytes(),
            summary: "Redid the agent's edit".into(),
        });
        self.pending_turn_op = Some(TurnOp::Redo { after });
        cx.notify();
        true
    }

    /// Puts back the version the file had when the tab opened.
    pub fn restore_opened(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some((bytes, _)) = &self.opened else {
            return;
        };
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Restore {
                bytes: bytes.clone(),
                summary: format!("Restored {} as it was when opened", self.file_name),
            });
        }
        cx.notify();
    }

    /// Puts the file back as it was right after history step `id`, as a new step, so nothing
    /// after it is lost: the versions it replaces stay in the history.
    pub fn restore_step(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.running {
            self.history_message = Some("Wait for the turn to end, then restore.".into());
            cx.notify();
            return;
        }
        let (Some(path), Some(hub)) = (&self.path, AgentHub::global(cx)) else {
            return;
        };
        let found = History::open(hub.data(), &canonical(path)).and_then(|history| {
            let summary = history.entry(id).map(|e| e.summary.clone());
            Ok(history.version_after(id)?.zip(summary))
        });
        match found {
            Ok(Some((bytes, summary))) => {
                if let Some(commands) = &self.commands {
                    let _ = commands.send(Command::Restore {
                        bytes,
                        summary: format!("Restored the version after \"{summary}\""),
                    });
                }
            }
            Ok(None) => {
                self.history_message = Some("That version is no longer kept.".into());
            }
            Err(err) => self.history_message = Some(format!("{err:#}")),
        }
        cx.notify();
    }

    /// Records the person's save as a step in the file's history, so the
    /// history popover lists it. `before` is what was on disk.
    pub fn record_person_save(&self, before: &[u8], after: &[u8], cx: &App) {
        let (Some(path), Some(hub)) = (&self.path, AgentHub::global(cx)) else {
            return;
        };
        // The chat now knows the disk holds the person's text, so the next
        // turn does not take the save for an outside change.
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::PersonSaved);
        }
        // During a turn the editor also holds the agent's edits so far; the
        // turn's own step records them.
        if before == after || self.running {
            return;
        }
        let summary = match (std::str::from_utf8(before), std::str::from_utf8(after)) {
            (Ok(before), Ok(after)) => {
                let (lines, _) = describe_change(before, after);
                format!("Edited {}", lines.to_lowercase())
            }
            _ => format!("Edited {}", self.file_name),
        };
        let result = History::open(hub.data(), &canonical(path)).and_then(|mut history| {
            history.record(
                margin_agent::history::Author::Person,
                EntryKind::Change,
                summary,
                before,
                after,
            )
        });
        if let Err(err) = result {
            log::warn!("cannot record the save in the history: {err:#}");
        }
    }

    pub fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history_open = !self.history_open;
        self.history_message = None;
        cx.notify();
    }

    pub fn close_history(&mut self, cx: &mut Context<Self>) {
        self.history_open = false;
        self.history_message = None;
        cx.notify();
    }

    /// The file's history, newest first.
    pub fn history_entries(&self, cx: &App) -> Vec<HistoryEntry> {
        let (Some(path), Some(hub)) = (&self.path, AgentHub::global(cx)) else {
            return Vec::new();
        };
        History::open(hub.data(), &canonical(path))
            .map(|h| h.entries().iter().rev().cloned().collect())
            .unwrap_or_default()
    }

    /// Notes that the agent's text grew, and redraws once it has been quiet for
    /// [`TEXT_QUIET`], so the working dots come back if the turn goes on without text.
    fn text_grew(&mut self, cx: &mut Context<Self>) {
        self.last_text_at = Some(Instant::now());
        self.quiet_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TEXT_QUIET).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    /// Expands or collapses the tool group that starts at `start`.
    pub fn toggle_tool_group(&mut self, start: usize, cx: &mut Context<Self>) {
        if !self.open_groups.remove(&start) {
            self.open_groups.insert(start);
        }
        cx.notify();
    }

    /// Shows or hides one tool call's input and output.
    pub fn toggle_tool_call(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(ChatItem::Tool { open, .. }) = self.items.get_mut(ix) {
            *open = !*open;
        }
        cx.notify();
    }

    pub fn toggle_thought(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(ChatItem::Thought { open, .. }) = self.items.get_mut(ix) {
            *open = !*open;
        }
        cx.notify();
    }
}

impl Drop for ChatPanel {
    fn drop(&mut self) {
        self.detach();
    }
}

/// What the agent gets for an element selected in a rendered page: its selector, and its
/// source lines when the source has it (an element a script made has none).
fn element_context(
    file_name: &str,
    text: &str,
    label: &str,
    selector: &str,
    range: std::ops::Range<usize>,
) -> PromptContext {
    let source = text
        .get(range.clone())
        .filter(|s| !s.is_empty())
        .map(|source| {
            let (first, last) = margin_agent::file_chat::selection_lines(text, &range);
            let lines = if first == last {
                format!("line {first}")
            } else {
                format!("lines {first}-{last}")
            };
            format!(
                // core-names: allow the language fence of a quoted source
                ", {lines} of the source (bytes {}..{}):\n```html\n{source}\n```",
                // core-names: end
                range.start,
                range.end
            )
        })
        .unwrap_or_else(|| ". The source does not have it; a script on the page made it.".into());
    PromptContext {
        label: label.to_string(),
        text: format!(
            "The person selected an element in the rendered page of {file_name}, CSS selector `{selector}`{source}"
        ),
        quote: None,
        sender: None,
    }
}

/// What the agent gets for a selection whose page wrote the sentence itself, as the diagram
/// editors do. The source is quoted only when the selection stands for bytes of it.
fn about_context(
    label: &str,
    about: &str,
    text: &str,
    range: std::ops::Range<usize>,
) -> PromptContext {
    let mut body = about.to_string();
    if let Some(source) = text.get(range).filter(|s| !s.is_empty()) {
        body.push_str(&format!("\nIts source:\n```\n{source}\n```"));
    }
    PromptContext {
        label: label.to_string(),
        text: body,
        quote: None,
        sender: None,
    }
}

/// What the agent gets with every prompt in an extension editor's tab: how to change the file,
/// and the person's selection if there is one. Without a selection the label is empty, so the
/// prompt shows no chip.
fn extension_context(
    file_name: &str,
    editor_label: &str,
    selection: Option<&margin_editor_protocol::protocol::Selection>,
) -> PromptContext {
    let mut text = format!(
        "{file_name} is open in the {editor_label} editor in Margin. Change it only through the \
         mcp__margin tools: their edits show in the editor at once and land in the file's history. \
         Do not edit the file on disk with shell commands, scripts or other skills."
    );
    let Some(selection) = selection else {
        return PromptContext {
            label: String::new(),
            text,
            quote: None,
            sender: None,
        };
    };
    text.push_str(&format!(
        "\nThe person selected {} in it. Its address is `{}`, which the editor's tools take as an id.",
        selection.label, selection.address
    ));
    if let Some(selected) = selection.text.as_deref().filter(|t| !t.is_empty()) {
        text.push_str(&format!("\nIts text:\n```\n{selected}\n```"));
    }
    PromptContext {
        label: selection.label.clone(),
        text,
        quote: None,
        sender: None,
    }
}

#[cfg(test)]
mod extension_context_tests {
    use super::{about_context, extension_context};

    #[test]
    fn a_chip_with_about_puts_that_sentence_in_the_prompt() {
        let about = "The person selected 2 shapes in a.excalidraw, in the Excalidraw editor: the elements with id a, b. Only these are selected.";
        let context = about_context("2 shapes", about, "{}", 0..0);
        assert_eq!(context.label, "2 shapes");
        assert_eq!(context.text, about);
        assert!(!context.text.contains("CSS selector"));
        let quoted = about_context("Box", about, "<p>hi</p>", 0..9);
        assert!(quoted.text.starts_with(about));
        assert!(quoted.text.contains("<p>hi</p>"));
    }
    use margin_editor_protocol::protocol::Selection;

    #[test]
    fn a_prompt_without_a_selection_says_how_to_change_the_file() {
        let context = extension_context("handbook.docx", "WordCraft", None);
        assert_eq!(context.label, "", "no chip without a selection");
        assert!(
            context
                .text
                .contains("handbook.docx is open in the WordCraft editor")
        );
        assert!(context.text.contains("mcp__margin tools"));
        assert!(context.text.contains("Do not edit the file on disk"));
    }

    #[test]
    fn a_selection_adds_its_address_and_text() {
        let selection = Selection {
            address: "4".into(),
            kind: "text".into(),
            label: "Paragraph 5".into(),
            text: Some("ceramicist".into()),
            rect: None,
            view_rect: None,
        };
        let context = extension_context("handbook.docx", "WordCraft", Some(&selection));
        assert_eq!(context.label, "Paragraph 5");
        assert!(context.text.contains("mcp__margin tools"));
        assert!(
            context
                .text
                .contains("The person selected Paragraph 5 in it. Its address is `4`")
        );
        assert!(context.text.contains("ceramicist"));
    }
}

/// Puts `text` in place of `range`, touching only the part that differs, so
/// the person's caret elsewhere stays where it is.
fn apply_edit(
    editor: &Entity<TextEditor>,
    current: &str,
    range: Range<usize>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<()> {
    match current.get(range.clone()) {
        Some(_) => match narrow_edit(current, range, text) {
            Some((narrow, middle)) => editor.replace_range(narrow, &middle, window, cx),
            None => Ok(()),
        },
        None => editor.replace_range(range, text, window, cx),
    }
}

/// The transcript rows for a saved chat.
fn items_from_transcript(items: &[TranscriptItem], history: Option<&History>) -> Vec<ChatItem> {
    let mut out = Vec::new();
    for item in items {
        out.push(match item {
            TranscriptItem::User {
                text,
                context,
                quote,
                attachments,
                sender,
            } => ChatItem::User {
                text: text.clone(),
                context: context.clone().filter(|l| !l.is_empty()),
                quote: quote.clone(),
                attachments: attachments.clone(),
                sender: sender.clone(),
            },
            TranscriptItem::Agent { text } => ChatItem::Agent { text: text.clone() },
            TranscriptItem::Thought { text } => ChatItem::Thought {
                text: text.clone(),
                open: false,
            },
            TranscriptItem::ToolCall {
                id,
                title,
                kind,
                status,
                input,
                output,
            } => ChatItem::Tool {
                class: tools::classify(kind, title, input.as_deref()),
                id: id.clone(),
                title: title.clone(),
                kind: kind.clone(),
                status: *status,
                input: input.clone(),
                output: output.clone(),
                open: false,
            },
            TranscriptItem::Plan { entries } => ChatItem::Plan {
                entries: entries.clone(),
            },
            TranscriptItem::Edited {
                entry_id,
                summary,
                bytes,
            } => match history.and_then(|h| h.entry(entry_id)) {
                Some(entry) if !(entry.is_agent() && entry.kind == EntryKind::Change) => {
                    ChatItem::Step {
                        text: step_text(entry),
                    }
                }
                _ => ChatItem::Edited {
                    entry_id: entry_id.clone(),
                    summary: summary.clone(),
                    bytes: *bytes,
                    change: None,
                },
            },
            TranscriptItem::Notice { text } => ChatItem::Notice { text: text.clone() },
        });
    }
    out
}

/// The rows and the saved model of `agent`'s chat of the file at `path`. A chat of an old file
/// that named no agent moves to `agent` first. An agent with no chat gets no rows.
fn load_agent_chat(
    data: &margin_agent::DataDir,
    path: &std::path::Path,
    agent: &str,
) -> (Vec<ChatItem>, Option<String>) {
    let path = canonical(path);
    let store = ChatStore::new(data);
    let Some(mut record) = store.load(&path).ok().flatten() else {
        return (Vec::new(), None);
    };
    if record.chats.contains_key(UNKNOWN_AGENT) && agent != UNKNOWN_AGENT {
        record.adopt_unknown(agent);
        if record.agent.is_none() {
            record.agent = Some(agent.to_string());
        }
        if let Err(err) = store.save(&record) {
            log::warn!("cannot move the unnamed chat to {agent}: {err:#}");
        }
    }
    let history = History::open(data, &path).ok();
    match record.chat(agent) {
        Some(chat) => (
            items_from_transcript(&chat.items, history.as_ref()),
            chat.model.clone(),
        ),
        None => (Vec::new(), None),
    }
}

/// One line for a step that is not an agent change.
fn step_text(entry: &HistoryEntry) -> String {
    format!(
        "{}. The file is saved.",
        entry.summary.trim_end_matches('.')
    )
}

#[cfg(test)]
mod tests;
