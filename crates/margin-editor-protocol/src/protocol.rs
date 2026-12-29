//! The messages of Margin's editor protocol (`designs/PROTOCOL.md`). Every message is a JSON
//! object with a `type` tag. One editor process serves several documents, so every message
//! except `hello` carries `doc`, the id Margin gave the document in `init`.
//!
//! File content travels as raw bytes after the JSON (`bytesLen`), not inside it. The messages
//! that carry bytes say so; [`crate::transport`] reads and writes them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version both sides send in `hello`.
pub const API: &str = "margin-1";

/// The argument Margin starts an editor executable with.
pub const EDITOR_ARG: &str = "--margin-editor";

/// The control channel is always this file descriptor in the editor process.
pub const CONTROL_FD: i32 = 3;

/// Linux only: the environment variable that names the GPU the host draws on, as the 32 hex
/// digits of its Vulkan device UUID. The editor opens its device on the same GPU, which matters
/// where a machine has more than one.
pub const SURFACE_ADAPTER_ENV: &str = "MARGIN_SURFACE_ADAPTER";

/// How the frames of a Linux surface reach the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceMode {
    /// A linear BGRA Vulkan image whose memory is a dma-buf. Both processes map it on the GPU.
    Dmabuf,
    /// A memfd. The editor copies each finished frame into it and the host uploads it.
    Memfd,
}

/// The capability an editor declares in `hello` to ask for file panels (`files/pick`).
pub const CAP_FILES: &str = "files";

/// The capability an editor declares in `hello` to take files dropped on its view
/// (`filesHovered` and `filesDropped` input). Without it Margin opens dropped files as tabs.
pub const CAP_FILES_DROP: &str = "files.drop";

/// The capability an editor declares in `hello` to export its document to the formats its
/// manifest lists (`export`, answered by `exported`).
pub const CAP_EXPORT: &str = "export";

/// The capability an editor declares in `hello` to show its own export screen when Margin sends
/// `showExport`. Margin's File menu then has one "Export…" item instead of a list of formats.
pub const CAP_EXPORT_SCREEN: &str = "export.screen";

/// The capability an editor declares in `hello` to write an export into a file that Margin
/// names, instead of sending the bytes over the control channel. Margin then puts `file` and
/// `target` in `export`, restarts the export's timeout at every `exportProgress`, and sends
/// `exportCancel` when it gives up. Needs `export`.
pub const CAP_EXPORT_FILE: &str = "export.file";

/// A view size in points plus the backing scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// A rectangle in view points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A rectangle in the document's own units, as the editor's tools use them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The file a document was opened from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    /// The file name, which tells the editor the format.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

/// What the person has selected, addressed the way the editor's own tools address it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// The format's address, for example a node id or `Sheet1!B2:C4`.
    pub address: String,
    /// `node`, `text`, `cell`, `range` and so on.
    pub kind: String,
    /// Short text for a person, for example `Sticky · Went well`.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The selection's bounds in document units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<DocRect>,
    /// The selection's bounds in view points, where Margin draws the context outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_rect: Option<Rect>,
}

/// What a file panel asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PickKind {
    /// One existing file.
    #[default]
    Open,
    /// One or more existing files.
    OpenMany,
    /// A folder.
    Folder,
    /// A new or existing file to write.
    Save,
}

/// One entry of a panel's type list: a name and its extensions, lowercase, without the dot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

/// A file panel the editor asks Margin to show (`files/pick`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickRequest {
    pub kind: PickKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FileFilter>,
    /// The folder the panel starts in. Without it, the panel starts in the folder of the tab's
    /// file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    /// The suggested file name of a save panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

/// Messages Margin (the host) sends to an editor process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostMessage {
    Hello {
        api: String,
    },
    /// Windows only. Two shared surfaces for a document, sent just before the `init` or `resize`
    /// that names `ids`. Each handle value is an NT handle that Margin duplicated into the
    /// editor's process. On macOS the surfaces travel over the Mach channel instead.
    Surfaces {
        doc: String,
        ids: [u32; 2],
        handles: [u64; 2],
        /// Size of both surfaces in device pixels.
        width: u32,
        height: u32,
    },
    /// Linux only. Two shared surfaces for a document, sent just before the `init` or `resize`
    /// that names `ids`. The descriptors of the two surfaces are attached to this message with
    /// `SCM_RIGHTS`, in the order of `ids`. `stride` is the row pitch in bytes. `config` names
    /// the Vulkan handle type and layout of a `dmabuf` surface, for example `dmabuf/linear`.
    SurfaceFds {
        doc: String,
        ids: [u32; 2],
        width: u32,
        height: u32,
        stride: u32,
        mode: SurfaceMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        config: Option<String>,
    },
    /// Linux only. The answer to `clipboard/read`: the text on the clipboard, or `None` when it
    /// holds none.
    #[serde(rename = "clipboard/text")]
    ClipboardText {
        id: u64,
        #[serde(default)]
        text: Option<String>,
    },
    /// Linux only. The answer to `clipboard/write`: `error` says why the text was not written.
    #[serde(rename = "clipboard/written")]
    ClipboardWritten {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Open a document. The file's bytes follow the JSON. The two surfaces travel over the
    /// surface channel just before this message, tagged with the same ids.
    Init {
        doc: String,
        file: FileInfo,
        #[serde(default)]
        theme: ThemeMode,
        view: View,
        surfaces: [u32; 2],
    },
    Resize {
        doc: String,
        width: f32,
        height: f32,
        scale: f32,
        surfaces: [u32; 2],
    },
    /// Margin stopped reading this surface, so the editor may draw into it again.
    FrameDone {
        doc: String,
        surface: u32,
    },
    Input {
        doc: String,
        events: Vec<InputEvent>,
    },
    Ime {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preedit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// The tab is hidden: release GPU memory and stop drawing.
    Suspend {
        doc: String,
    },
    Resume {
        doc: String,
    },
    Theme {
        doc: String,
        mode: ThemeMode,
    },
    /// Encode the document and send it in `save`. `id` is set when the agent core asked, and
    /// comes back in the `save`.
    RequestSave {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// Margin wrote the bytes of the oldest unanswered `save`.
    Saved {
        doc: String,
    },
    /// Margin could not write the oldest unanswered `save`.
    SaveFailed {
        doc: String,
        error: String,
    },
    /// Replace the document with the bytes that follow, for example after an undo or a change on
    /// disk. Sent only when the editor has no unsaved edits, or when Margin owns them (undo).
    Reload {
        doc: String,
    },
    /// Encode the document without saving it and send it in `encoded`. Margin uses this for its
    /// history snapshots.
    Encode {
        doc: String,
        id: u64,
    },
    /// Export the document as it is in memory, unsaved changes included, to the manifest's
    /// format `format`, and send it in `exported`. Changes nothing in the editor. Sent only to
    /// an editor that declared `export`.
    Export {
        doc: String,
        id: u64,
        format: String,
        /// The values of the format's declared options, by option id. Left out when the format
        /// has no options, so an older editor sees the same message as before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<serde_json::Map<String, Value>>,
        /// The temporary file to write the export into, instead of sending its bytes. Margin
        /// names it in the target's folder and moves it to `target` when the editor answers
        /// `written`. Sent only to an editor that declared `export.file`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        /// The path the export will end up at, so an editor can refuse a target that is one of
        /// its own source files. Sent with `file`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    /// Margin gave up on the export `id`: stop working and remove nothing, Margin removes the
    /// temporary file. Sent only to an editor that declared `export.file`. The editor may still
    /// answer `exported`, which Margin ignores.
    ExportCancel {
        doc: String,
        id: u64,
    },
    /// The person chose File > Export. Show the editor's own export screen. Changes nothing in
    /// the document. Sent only to an editor that declared `export.screen`.
    ShowExport {
        doc: String,
    },
    /// One MCP JSON-RPC message, passed through unchanged.
    Mcp {
        doc: String,
        message: Value,
    },
    /// The tab closed. Forget the document.
    Close {
        doc: String,
    },
    /// Margin left presentation mode on its own (Esc twice, or the window left full screen).
    /// Sent with `on: false` only, after the editor's own `present { on: true }`.
    Present {
        doc: String,
        on: bool,
    },
    /// The answer to `files/pick` `id`: the chosen paths, or `None` when the panel was cancelled
    /// or could not show.
    #[serde(rename = "files/picked")]
    FilesPicked {
        doc: String,
        id: u64,
        #[serde(default)]
        paths: Option<Vec<String>>,
    },
}

/// Messages an editor process sends to Margin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditorMessage {
    Hello {
        api: String,
        capabilities: Vec<String>,
    },
    /// The document is open. `error` says why the file did not open; the editor then shows the
    /// error and refuses to save.
    Ready {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Linux only. The editor could not use the surfaces `ids` (for example it cannot import the
    /// dma-buf). Margin answers with a pair in `memfd` mode.
    SurfaceFailed {
        doc: String,
        ids: [u32; 2],
        reason: String,
    },
    /// Linux only. The editor wants the text on the clipboard. Answered by `clipboard/text` with
    /// the same `id`. On Wayland only the process with a window may read the clipboard, so the
    /// editor asks Margin.
    #[serde(rename = "clipboard/read")]
    ClipboardRead {
        id: u64,
    },
    /// Linux only. The editor puts `text` on the clipboard. Answered by `clipboard/written`.
    #[serde(rename = "clipboard/write")]
    ClipboardWrite {
        id: u64,
        text: String,
    },
    /// The surface holds a finished frame. Sent only after the GPU work completed.
    Frame {
        doc: String,
        surface: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        damage: Option<Vec<Rect>>,
    },
    /// Where the IME candidate window should sit, in view points. `None` when no text field has
    /// focus.
    Caret {
        doc: String,
        rect: Option<Rect>,
    },
    Cursor {
        doc: String,
        shape: CursorShape,
    },
    /// Presentation mode (a slide show): with `on`, Margin shows only this document's surface,
    /// filling the display in full screen, until the editor sends `on: false` or Margin leaves it
    /// itself and says so with its own `present { on: false }`.
    Present {
        doc: String,
        on: bool,
    },
    /// The unsaved-changes flag changed.
    Dirty {
        doc: String,
        dirty: bool,
    },
    /// The encoded document follows, for Margin to write. Sent after `requestSave`, or when the
    /// person saves inside the editor. With `error`, nothing follows and nothing is to be written.
    Save {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `encode`: the encoded document follows, or `error` says why there is none.
    Encoded {
        doc: String,
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `export`: the exported bytes follow, or `error` says why there are none.
    /// `warnings` are short sentences for the person, one per thing that could not be exported
    /// faithfully. `scriptHashes` are CSP hashes (`sha256-<base64>`) of the export's own inline
    /// scripts, for a page export whose viewer must run.
    Exported {
        doc: String,
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        script_hashes: Vec<String>,
        /// The export is complete in the request's `file` and no bytes follow. Left out for an
        /// answer that carries the bytes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        written: bool,
    },
    /// The export `id` is still working. Margin restarts its timeout. Sent while an export
    /// runs, any number of times, before `exported`.
    ExportProgress {
        doc: String,
        id: u64,
        /// How much is done, from 0 to 1, when the editor knows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fraction: Option<f32>,
        /// A short phrase for what the editor is doing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The selection after it stayed the same for 250 ms, or `None` when nothing is selected.
    Selection {
        doc: String,
        selection: Option<Selection>,
    },
    Mcp {
        doc: String,
        message: Value,
    },
    /// Show a file panel. Answered by `files/picked` with the same `id`. One panel at a time per
    /// document: a second request while one is open is answered cancelled. Needs the `files`
    /// capability.
    #[serde(rename = "files/pick")]
    FilesPick {
        doc: String,
        id: u64,
        request: PickRequest,
    },
    /// Files dropped on the view (`filesDropped` input) that the editor does not take. Margin
    /// opens them as it opens files dropped anywhere else: as new tabs.
    DropRefused {
        doc: String,
        paths: Vec<String>,
    },
}

impl HostMessage {
    /// The document the message is about, `None` for `hello`.
    pub fn doc(&self) -> Option<&str> {
        match self {
            Self::Hello { .. } | Self::ClipboardText { .. } | Self::ClipboardWritten { .. } => None,
            Self::Init { doc, .. }
            | Self::Surfaces { doc, .. }
            | Self::SurfaceFds { doc, .. }
            | Self::Resize { doc, .. }
            | Self::FrameDone { doc, .. }
            | Self::Input { doc, .. }
            | Self::Ime { doc, .. }
            | Self::Suspend { doc }
            | Self::Resume { doc }
            | Self::Theme { doc, .. }
            | Self::RequestSave { doc, .. }
            | Self::Saved { doc }
            | Self::SaveFailed { doc, .. }
            | Self::Reload { doc }
            | Self::Encode { doc, .. }
            | Self::Export { doc, .. }
            | Self::ExportCancel { doc, .. }
            | Self::ShowExport { doc }
            | Self::Mcp { doc, .. }
            | Self::Close { doc }
            | Self::Present { doc, .. }
            | Self::FilesPicked { doc, .. } => Some(doc),
        }
    }
}

impl EditorMessage {
    /// The document the message is about, `None` for `hello`.
    pub fn doc(&self) -> Option<&str> {
        match self {
            Self::Hello { .. } | Self::ClipboardRead { .. } | Self::ClipboardWrite { .. } => None,
            Self::SurfaceFailed { doc, .. }
            | Self::Ready { doc, .. }
            | Self::Frame { doc, .. }
            | Self::Caret { doc, .. }
            | Self::Cursor { doc, .. }
            | Self::Present { doc, .. }
            | Self::Dirty { doc, .. }
            | Self::Save { doc, .. }
            | Self::Encoded { doc, .. }
            | Self::Exported { doc, .. }
            | Self::ExportProgress { doc, .. }
            | Self::Selection { doc, .. }
            | Self::Mcp { doc, .. }
            | Self::FilesPick { doc, .. }
            | Self::DropRefused { doc, .. } => Some(doc),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorShape {
    #[default]
    Default,
    Text,
    Pointer,
    Crosshair,
    Grab,
    Grabbing,
    ResizeH,
    ResizeV,
    NotAllowed,
    /// No cursor, for example during a slide show while the pointer is still.
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub alt: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cmd: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelUnit {
    Pixel,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelPhase {
    Started,
    Moved,
    Ended,
}

/// One input event. Positions are in view points, relative to the view's top left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InputEvent {
    PointerMove {
        x: f32,
        y: f32,
        mods: Modifiers,
    },
    PointerDown {
        x: f32,
        y: f32,
        button: PointerButton,
        mods: Modifiers,
        /// 1 for a single click, 2 for a double click.
        #[serde(default = "one", skip_serializing_if = "is_one")]
        clicks: u32,
    },
    PointerUp {
        x: f32,
        y: f32,
        button: PointerButton,
        mods: Modifiers,
    },
    PointerLeave,
    Wheel {
        dx: f32,
        dy: f32,
        unit: WheelUnit,
        phase: WheelPhase,
        mods: Modifiers,
    },
    /// Pinch to zoom: `delta` is the change in magnification, 0.1 for 10 % larger.
    Zoom {
        x: f32,
        y: f32,
        delta: f32,
    },
    /// `key` uses GPUI's key names: `a`, `backspace`, `left`, `enter` and so on. Text arrives
    /// separately, through `ime`, because the host's input handler owns text.
    KeyDown {
        key: String,
        mods: Modifiers,
        repeat: bool,
    },
    KeyUp {
        key: String,
        mods: Modifiers,
    },
    Focus {
        focused: bool,
    },
    /// Files from another app are held over the view, at the pointer's last position. An empty
    /// list means they left. Sent only to an editor with the `files.drop` capability.
    FilesHovered {
        paths: Vec<String>,
    },
    /// Files let go over the view at `x`, `y`. The editor answers `dropRefused` with those it
    /// does not take. Sent only to an editor with the `files.drop` capability.
    FilesDropped {
        x: f32,
        y: f32,
        paths: Vec<String>,
    },
}

fn one() -> u32 {
    1
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_messages_use_type_tags_and_camel_case() -> anyhow::Result<()> {
        let message = HostMessage::Init {
            doc: "d1".into(),
            file: FileInfo {
                name: "retro.figcraft".into(),
                path: None,
                read_only: true,
            },
            theme: ThemeMode::Dark,
            view: View {
                width: 640.0,
                height: 480.0,
                scale: 2.0,
            },
            surfaces: [1, 2],
        };
        let json = serde_json::to_string(&message)?;
        assert_eq!(
            json,
            r#"{"type":"init","doc":"d1","file":{"name":"retro.figcraft","readOnly":true},"theme":"dark","view":{"width":640.0,"height":480.0,"scale":2.0},"surfaces":[1,2]}"#
        );
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        let done = serde_json::to_string(&HostMessage::FrameDone {
            doc: "d1".into(),
            surface: 2,
        })?;
        assert_eq!(done, r#"{"type":"frameDone","doc":"d1","surface":2}"#);
        let surfaces = serde_json::to_string(&HostMessage::Surfaces {
            doc: "d1".into(),
            ids: [1, 2],
            handles: [4096, 4100],
            width: 1280,
            height: 960,
        })?;
        assert_eq!(
            surfaces,
            r#"{"type":"surfaces","doc":"d1","ids":[1,2],"handles":[4096,4100],"width":1280,"height":960}"#
        );
        let save = serde_json::to_string(&HostMessage::RequestSave {
            doc: "d1".into(),
            id: None,
        })?;
        assert_eq!(save, r#"{"type":"requestSave","doc":"d1"}"#);
        Ok(())
    }

    #[test]
    fn linux_surface_and_clipboard_messages_round_trip() -> anyhow::Result<()> {
        let surfaces = HostMessage::SurfaceFds {
            doc: "d1".into(),
            ids: [3, 4],
            width: 1280,
            height: 960,
            stride: 5120,
            mode: SurfaceMode::Dmabuf,
            config: Some("dmabuf/linear".into()),
        };
        let json = serde_json::to_string(&surfaces)?;
        assert_eq!(
            json,
            r#"{"type":"surfaceFds","doc":"d1","ids":[3,4],"width":1280,"height":960,"stride":5120,"mode":"dmabuf","config":"dmabuf/linear"}"#
        );
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, surfaces);
        assert_eq!(surfaces.doc(), Some("d1"));

        let read = EditorMessage::ClipboardRead { id: 5 };
        assert_eq!(
            serde_json::to_string(&read)?,
            r#"{"type":"clipboard/read","id":5}"#
        );
        assert_eq!(read.doc(), None);
        let write = EditorMessage::ClipboardWrite {
            id: 6,
            text: "a\nb".into(),
        };
        let json = serde_json::to_string(&write)?;
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, write);

        let text = HostMessage::ClipboardText {
            id: 5,
            text: Some("é".into()),
        };
        let json = serde_json::to_string(&text)?;
        assert_eq!(json, r#"{"type":"clipboard/text","id":5,"text":"é"}"#);
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, text);
        // An empty clipboard: `text` is null or left out.
        assert_eq!(
            serde_json::from_str::<HostMessage>(r#"{"type":"clipboard/text","id":5}"#)?,
            HostMessage::ClipboardText { id: 5, text: None }
        );
        let written = HostMessage::ClipboardWritten {
            id: 6,
            error: Some("busy".into()),
        };
        let json = serde_json::to_string(&written)?;
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, written);
        assert_eq!(written.doc(), None);

        let failed = EditorMessage::SurfaceFailed {
            doc: "d1".into(),
            ids: [3, 4],
            reason: "no dma-buf".into(),
        };
        let json = serde_json::to_string(&failed)?;
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, failed);
        assert_eq!(failed.doc(), Some("d1"));
        Ok(())
    }

    #[test]
    fn input_events_round_trip() -> anyhow::Result<()> {
        let message = HostMessage::Input {
            doc: "d1".into(),
            events: vec![
                InputEvent::PointerDown {
                    x: 1.0,
                    y: 2.0,
                    button: PointerButton::Left,
                    mods: Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                    clicks: 1,
                },
                InputEvent::KeyDown {
                    key: "backspace".into(),
                    mods: Modifiers::default(),
                    repeat: false,
                },
            ],
        };
        let json = serde_json::to_string(&message)?;
        assert!(json.contains(r#""kind":"pointerDown""#));
        assert!(json.contains(r#""mods":{"shift":true}"#));
        assert!(!json.contains("clicks"));
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        Ok(())
    }

    #[test]
    fn editor_messages_round_trip() -> anyhow::Result<()> {
        let cursor = EditorMessage::Cursor {
            doc: "d1".into(),
            shape: CursorShape::ResizeH,
        };
        let json = serde_json::to_string(&cursor)?;
        assert_eq!(json, r#"{"type":"cursor","doc":"d1","shape":"resizeH"}"#);
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, cursor);
        let selection = EditorMessage::Selection {
            doc: "d1".into(),
            selection: Some(Selection {
                address: "12:4".into(),
                kind: "node".into(),
                label: "Sticky · Went well".into(),
                view_rect: Some(Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.0,
                }),
                ..Default::default()
            }),
        };
        let json = serde_json::to_string(&selection)?;
        assert!(json.contains(r#""viewRect":{"x":1.0"#));
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, selection);
        let ime = serde_json::from_str::<HostMessage>(r#"{"type":"ime","doc":"d1","commit":"é"}"#)?;
        assert_eq!(
            ime,
            HostMessage::Ime {
                doc: "d1".into(),
                preedit: None,
                commit: Some("é".into())
            }
        );
        // A `bytesLen` field the transport added is ignored by the message types.
        let save = serde_json::from_str::<EditorMessage>(
            r#"{"type":"save","doc":"d1","id":4,"bytesLen":10}"#,
        )?;
        assert_eq!(
            save,
            EditorMessage::Save {
                doc: "d1".into(),
                id: Some(4),
                error: None
            }
        );
        assert_eq!(save.doc(), Some("d1"));
        Ok(())
    }

    #[test]
    fn export_and_its_answer_round_trip() -> anyhow::Result<()> {
        let request = HostMessage::Export {
            doc: "d1".into(),
            id: 7,
            format: "page".into(),
            options: None,
            file: None,
            target: None,
        };
        assert_eq!(
            serde_json::to_value(&request)?,
            serde_json::json!({"type":"export","doc":"d1","id":7,"format":"page"})
        );
        let with_options = HostMessage::Export {
            doc: "d1".into(),
            id: 8,
            format: "text".into(),
            options: serde_json::json!({"upper": true}).as_object().cloned(),
            file: None,
            target: None,
        };
        assert_eq!(
            serde_json::to_value(&with_options)?,
            serde_json::json!({"type":"export","doc":"d1","id":8,"format":"text",
                "options":{"upper":true}})
        );
        assert_eq!(
            serde_json::from_value::<HostMessage>(serde_json::to_value(&with_options)?)?,
            with_options
        );
        let show = HostMessage::ShowExport { doc: "d1".into() };
        assert_eq!(
            serde_json::to_value(&show)?,
            serde_json::json!({"type":"showExport","doc":"d1"})
        );
        assert_eq!(show.doc(), Some("d1"));
        assert_eq!(
            serde_json::from_value::<HostMessage>(serde_json::to_value(&request)?)?,
            request
        );
        assert_eq!(request.doc(), Some("d1"));
        let answer = EditorMessage::Exported {
            doc: "d1".into(),
            id: 7,
            error: None,
            warnings: vec!["The font Söhne is missing.".into()],
            script_hashes: vec!["sha256-abc=".into()],
            written: false,
        };
        assert_eq!(
            serde_json::to_value(&answer)?,
            serde_json::json!({"type":"exported","doc":"d1","id":7,
                "warnings":["The font Söhne is missing."],"scriptHashes":["sha256-abc="]})
        );
        assert_eq!(
            serde_json::from_value::<EditorMessage>(serde_json::to_value(&answer)?)?,
            answer
        );
        // Both lists may be left out, and a `bytesLen` the transport added is ignored.
        let bare: EditorMessage = serde_json::from_str(
            r#"{"type":"exported","doc":"d1","id":8,"error":"no","bytesLen":0}"#,
        )?;
        assert_eq!(
            bare,
            EditorMessage::Exported {
                doc: "d1".into(),
                id: 8,
                error: Some("no".into()),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
                written: false,
            }
        );
        assert_eq!(bare.doc(), Some("d1"));
        Ok(())
    }

    #[test]
    fn a_file_export_its_progress_and_its_cancel_round_trip() -> anyhow::Result<()> {
        let request = HostMessage::Export {
            doc: "d1".into(),
            id: 7,
            format: "mp4".into(),
            options: None,
            file: Some("/v/.a.mp4.margin-export-x".into()),
            target: Some("/v/a.mp4".into()),
        };
        assert_eq!(
            serde_json::to_value(&request)?,
            serde_json::json!({"type":"export","doc":"d1","id":7,"format":"mp4",
                "file":"/v/.a.mp4.margin-export-x","target":"/v/a.mp4"})
        );
        assert_eq!(
            serde_json::from_value::<HostMessage>(serde_json::to_value(&request)?)?,
            request
        );
        let cancel = HostMessage::ExportCancel {
            doc: "d1".into(),
            id: 7,
        };
        assert_eq!(
            serde_json::to_value(&cancel)?,
            serde_json::json!({"type":"exportCancel","doc":"d1","id":7})
        );
        assert_eq!(cancel.doc(), Some("d1"));
        let progress = EditorMessage::ExportProgress {
            doc: "d1".into(),
            id: 7,
            fraction: Some(0.5),
            detail: Some("Encoding".into()),
        };
        assert_eq!(
            serde_json::to_value(&progress)?,
            serde_json::json!({"type":"exportProgress","doc":"d1","id":7,
                "fraction":0.5,"detail":"Encoding"})
        );
        assert_eq!(
            serde_json::from_value::<EditorMessage>(serde_json::to_value(&progress)?)?,
            progress
        );
        let bare: EditorMessage =
            serde_json::from_str(r#"{"type":"exportProgress","doc":"d1","id":7}"#)?;
        assert_eq!(
            bare,
            EditorMessage::ExportProgress {
                doc: "d1".into(),
                id: 7,
                fraction: None,
                detail: None
            }
        );
        assert_eq!(bare.doc(), Some("d1"));
        let written = EditorMessage::Exported {
            doc: "d1".into(),
            id: 7,
            error: None,
            warnings: Vec::new(),
            script_hashes: Vec::new(),
            written: true,
        };
        assert_eq!(
            serde_json::to_value(&written)?,
            serde_json::json!({"type":"exported","doc":"d1","id":7,"written":true})
        );
        assert_eq!(
            serde_json::from_value::<EditorMessage>(serde_json::to_value(&written)?)?,
            written
        );
        Ok(())
    }

    #[test]
    fn files_pick_and_its_answer_round_trip() -> anyhow::Result<()> {
        let pick = EditorMessage::FilesPick {
            doc: "d1".into(),
            id: 7,
            request: PickRequest {
                kind: PickKind::Open,
                title: Some("Choose a photo".into()),
                filters: vec![FileFilter {
                    name: "Image".into(),
                    extensions: vec!["png".into(), "jpg".into()],
                }],
                directory: None,
                file_name: None,
            },
        };
        let json = serde_json::to_string(&pick)?;
        assert_eq!(
            json,
            r#"{"type":"files/pick","doc":"d1","id":7,"request":{"kind":"open","title":"Choose a photo","filters":[{"name":"Image","extensions":["png","jpg"]}]}}"#
        );
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, pick);
        assert_eq!(pick.doc(), Some("d1"));

        let save = serde_json::from_str::<EditorMessage>(
            r#"{"type":"files/pick","doc":"d1","id":8,"request":{"kind":"save","directory":"/tmp","fileName":"page 1.png"}}"#,
        )?;
        let EditorMessage::FilesPick { request, .. } = save else {
            anyhow::bail!("not a pick: {save:?}");
        };
        assert_eq!(request.kind, PickKind::Save);
        assert_eq!(request.directory.as_deref(), Some("/tmp"));
        assert_eq!(request.file_name.as_deref(), Some("page 1.png"));
        assert!(request.filters.is_empty());

        let chosen = HostMessage::FilesPicked {
            doc: "d1".into(),
            id: 7,
            paths: Some(vec!["/Users/a/photo.jpg".into()]),
        };
        let json = serde_json::to_string(&chosen)?;
        assert_eq!(
            json,
            r#"{"type":"files/picked","doc":"d1","id":7,"paths":["/Users/a/photo.jpg"]}"#
        );
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, chosen);
        // Cancelled: no paths, whether `null` or left out.
        let cancelled = HostMessage::FilesPicked {
            doc: "d1".into(),
            id: 7,
            paths: None,
        };
        assert_eq!(
            serde_json::from_str::<HostMessage>(r#"{"type":"files/picked","doc":"d1","id":7}"#)?,
            cancelled
        );
        assert_eq!(
            serde_json::from_str::<HostMessage>(&serde_json::to_string(&cancelled)?)?,
            cancelled
        );
        Ok(())
    }

    #[test]
    fn file_drops_round_trip() -> anyhow::Result<()> {
        let message = HostMessage::Input {
            doc: "d1".into(),
            events: vec![
                InputEvent::FilesHovered {
                    paths: vec!["/a.png".into()],
                },
                InputEvent::FilesDropped {
                    x: 10.0,
                    y: 20.0,
                    paths: vec!["/a.png".into()],
                },
            ],
        };
        let json = serde_json::to_string(&message)?;
        assert!(json.contains(r#"{"kind":"filesHovered","paths":["/a.png"]}"#));
        assert!(json.contains(r#"{"kind":"filesDropped","x":10.0,"y":20.0,"paths":["/a.png"]}"#));
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        let refused = EditorMessage::DropRefused {
            doc: "d1".into(),
            paths: vec!["/b.pdf".into()],
        };
        let json = serde_json::to_string(&refused)?;
        assert_eq!(
            json,
            r#"{"type":"dropRefused","doc":"d1","paths":["/b.pdf"]}"#
        );
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, refused);
        Ok(())
    }
}
