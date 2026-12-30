# Margin editor protocol

Status: partly built, 2026-12-22. Task T18 added file panels and file drops (capabilities `files` and `files.drop`, see section 7). Task T5 added the `create` field, the one-file-per-tab rules and Margin's shortcuts (see "Manifest" and "One file per tab"). Task T4 built the transport, frames and input, the file lifecycle, selection and MCP pass-through, in `crates/margin-editor-protocol` (messages, framing, Mach channel), `editors/margin-editor` (the editor side) and `crates/margin/src/extensions` (the host side). "What is built" below lists the differences from this proposal. `history`, `highlight`, clipboard and the sandbox are not built yet.

## What is built

The messages are the Rust types in `crates/margin-editor-protocol/src/protocol.rs`. Compared with the proposal:

- `init` carries `file { name, path, readOnly }`, `theme` (`light` or `dark`), `view` and `surfaces`, and the file's bytes follow (`bytesLen`). The editor answers `ready { doc, error? }`; with `error` the file did not open and the editor refuses to save it.
- `requestSave { doc, id? }` and `save { doc, id?, error? }`. Margin sets `id` when the agent core saves after a turn, so that save goes back to the waiting agent core instead of the tab. A `save` the editor sends by itself (its own File > Save) has no `id`. Each `save` without `error` is answered by `saved` or `saveFailed`, in order.
- New: `encode { doc, id }`, answered by `encoded { doc, id, error? }` with the bytes. It encodes without saving, and Margin keeps the bytes as history snapshots. An unchanged document should encode to the same bytes. The `encoded` reply may come after later messages: an editor can encode on a worker thread, and Margin matches replies by `id`.
- New: `close { doc }` when a tab closes. When a process serves no document, Margin closes its control channel and the editor exits.
- `selection` carries `rect` in document units and `viewRect` in view points. Margin draws the `context` outline and the "In chat" label at `viewRect`, so `highlight` is not needed for that. The editor sends the selection once it has stayed the same for 250 ms, and at once when only `viewRect` changes (a scroll or zoom).
- `theme { doc, mode }` is sent when Margin's appearance changes.
- `input` has `zoom { x, y, delta }`, and `pointerDown` has `clicks`.
- Open question 1 is answered by the bootstrap-name rendezvous (T1). Open question 2 by the vendored BGRA patch of GPUI (T1).
- Every message carries `doc`. One process serves every tab of its editor type, and the Mach surface channel keeps pairs that arrive for another document until their `init` or `resize` asks for them.

- New: `present { doc, on }`, presentation mode, for a slide show or a prototype. The editor sends `present { on: true }` when it starts one and `present { on: false }` when it ends. Margin puts the window into macOS full screen (unless it already is) and shows only that document's surface, filling the display: no tabs, title bar or chat. Input goes to the editor as usual, and the surface is resized to the display at its full backing scale. When the editor leaves, Margin restores the window as it was. Margin also leaves on its own, on a second Esc within 600 ms or when the window leaves full screen (the green button, Ctrl+Cmd+F), and then sends the editor `present { on: false }`. An egui editor gets this from `margin-editor`: `ViewportCommand::Fullscreen(true)` and `(false)` become `present`, and Margin's own exit calls `Editor::present_ended`.
- `cursor` has the shape `hidden`: Margin hides the pointer until the mouse moves (a slide show hides it while the pointer is still).

- New: `export { doc, id, format }` and `exported { doc, id, error?, warnings, scriptHashes }` with the bytes (capability `export`, see section 8). `crates/margin/src/export` is the core service, `margin-editor` has `Editor::export` and `script_hash`, and `crates/margin-test-editor` is a test extension that proves them. Component and web extensions export through an exporter module (`EXTENSIONS.md`).
- New: capability `export.file`. An editor that declares it writes an export into a temporary file that Margin names in the target's folder, instead of sending the bytes, sends `exportProgress { doc, id, fraction?, detail? }` while it works, and is sent `exportCancel { doc, id }` when Margin gives up. `export` gains `file` and `target`, and `exported` gains `written` (see section 8). `margin-editor` has `Editor::begin_export`, `poll_export`, `cancel_export` and `Options::with_export_file`, and the test extension proves it with `#size`, `#slow` and `#source`.
- New: `showExport { doc }` and the capability `export.screen`, and an optional `options` object on `export` (see section 8). An editor that shows its own export screen declares `export.screen`, and File > Export then sends it `showExport` instead of listing formats. `margin-editor` has `Editor::show_export`, `Editor::export_with` and `Editor::export_job_with`, and `margin_editor::commands` marks the commands Margin blocks in an editor's `command_list`.

Margin's development extensions folder is `MARGIN_EXTENSIONS_DIR`. Each folder in it with a `margin-extension.json` is an extension. Installed extensions come from the catalog (see "Catalog"); an extension in the development folder wins over an installed one with the same id.

Margin hosts each file-type editor as a native child process. The protocol is Band's editor protocol (extension API 1, `band-extensions/crates/band-editor`) with Margin's additions. An editor built for Band keeps its `Editor` trait implementation and its MCP server. What changes is the transport, plus a few messages for drawing, input, history and highlighting.

## What Band's protocol already gives

Band runs the editor's web build in a sandboxed iframe and talks to it over a `MessagePort`.

| Direction | Message | Meaning |
|---|---|---|
| host → editor | `init { file: { name, path, mime, bytes, readOnly }, theme, layout? }` | Open these bytes |
| editor → host | `ready` | The file is open |
| editor → host | `dirty { dirty }` | Unsaved-changes flag changed |
| host → editor | `requestSave` | Encode and send the file |
| editor → host | `save { bytes }`, answered by `saved` or `saveFailed { error }` | The host writes the file |
| host → editor | `reload { bytes }` | The file changed on disk. Sent only when the tab has no unsaved edits |
| host → editor | `theme { mode, tokens }`, `layout { layout }` | Appearance |
| editor → host | `selection { address, kind, label, text?, rect? }` or `null` | Sent once the selection has stayed the same for 250 ms |
| host ↔ editor | `mcp { message }` | One MCP JSON-RPC request or reply, passed through unchanged |

The agent edits the document only through the editor's own MCP tools, listed in `tools.json`. There is no shared edit operation across editors. What all editors share is the file lifecycle, the selection format and MCP pass-through. Selection addresses are the strings each editor's own tools accept, for example `Sheet1!B2:C4` in GridCraft and `slide2!<shape id>` in DeckCraft.

## Margin's additions

Every addition is marked with the capability that turns it on. An editor declares its capabilities in its `hello` reply, and Margin uses only what was declared.

### 1. Native transport

- Margin starts the editor's executable as a child process: `<executable> --margin-editor`.
- **Control channel:** a Unix socket passed as file descriptor 3. Each message is a 4-byte little-endian length followed by that many bytes of JSON. A message with binary content has `"bytesLen": n` in its JSON and is followed by exactly `n` raw bytes. This replaces `ArrayBuffer` transfer.
- **Surface channel (macOS):** Margin sends IOSurfaces to the child as Mach ports, made with `IOSurfaceCreateMachPort`. A Unix socket can't carry a Mach port, so the child receives a Mach port at spawn, the way Chromium's `MachPortRendezvous` does. How exactly to do this is open question 1.
- **Control channel (Windows):** two anonymous pipes with the same framing, one for each direction. Margin makes them inheritable and starts the child with `CreateProcessW` and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, so only these two handles reach it. The child finds them by the handle values in `MARGIN_CONTROL_IN` (host messages) and `MARGIN_CONTROL_OUT` (editor messages).
- **Surface channel (Windows):** each surface is a BGRA D3D11 texture made with `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`. Margin makes an NT handle with `IDXGIResource1::CreateSharedHandle` and duplicates it into the child with `DuplicateHandle`. The handle values travel in `surfaces { doc, ids, handles, width, height }` on the control channel, ahead of the `init` or `resize` that names the pair. The child opens them on its own Direct3D 12 device with `OpenSharedHandle`. The child flushes and waits on its GPU work before it sends `frame`, and Margin reads the texture only after that message. Margin shows the texture through a patched GPUI (`vendor/gpui/PATCHES.md`).
- **Handshake:** Margin sends `hello { api: "margin-1" }`. The editor answers `hello { api: "margin-1", capabilities: [...] }`.
- **Several documents per process:** one process serves every open tab of its editor type. Every message carries `doc`, a string id that Margin assigns in `init`. Band's messages are unchanged apart from this field.

- **Surface channel (Linux):** the host allocates the surfaces and sends their file descriptors with `SCM_RIGHTS` on the control socket (descriptor 3). A `surfaceFds { doc, ids, width, height, stride, mode, config? }` message names the pair and carries the two descriptors in the order of `ids`, ahead of the `init` or `resize` that uses them. The editor reads the control socket with `recvmsg`, so the descriptors that came with a message are queued for it. `stride` is the row pitch in bytes. `mode` is `dmabuf` or `memfd`.
  - `dmabuf` (the default): a linear BGRA8 Vulkan image whose memory the host exports (`vkGetMemoryFdKHR`) on the renderer's own device. `config` names the handle type and layout (`dmabuf/linear`). The editor imports it on its own Vulkan device and draws into it. The host starts the editor with `MARGIN_SURFACE_ADAPTER` set to the 32 hex digits of its GPU's Vulkan device UUID, and the editor opens its device on that GPU.
  - `memfd` (the fallback): a memfd of `stride * height` bytes. The editor draws into a private texture, copies it to a buffer and writes the rows into the memfd, then sends `frame`. The host uploads the memfd when `frame` arrives. The host uses it when its renderer is not on Vulkan (`WGPU_BACKEND=gl`), when the adapter cannot export and import a dma-buf, and after a failure: `surfaceFailed { doc, ids, reason }` from an editor that cannot import the pair makes the host send a memfd pair in a `resize`. `SURFACE_SIM_NO_DMABUF=1` switches dma-buf support off for tests.
  - As on Windows, the editor finishes its GPU work before it sends `frame`, and the host reads the surface only after that message. There are no explicit GPU sync objects.
- **Clipboard (Linux):** on Wayland only a process with a window may read or set the clipboard, and the editor has none. The editor sends `clipboard/read { id }` and the host answers `clipboard/text { id, text }` (`text` is null when the clipboard holds no text). The editor sends `clipboard/write { id, text }` and the host answers `clipboard/written { id, error? }`. These messages carry no `doc`; any open document's tab answers. Text only: pictures, HTML and file lists do not cross. macOS and Windows editors keep their system pasteboard and never send these.

### 2. Frames and input (required)

Margin draws the editor's pixels. The editor never opens a window.

| Direction | Message | Meaning |
|---|---|---|
| host → editor | `init { ..., view: { width, height, scale }, surfaces: [0, 1] }` | View size in points, the backing scale, and two surface ids, sent with the IOSurfaces over the surface channel |
| host → editor | `resize { width, height, scale, surfaces }` | New size and new surfaces |
| editor → host | `frame { surface, damage? }` | This surface holds a finished frame. Send it only after the GPU work has completed. `damage` lists the rectangles that changed, in points |
| host → editor | `frameDone { surface }` | Margin has stopped reading this surface, so the editor may draw into it again |
| host → editor | `input { events }` | Pointer move, down and up (with button, position in points and modifiers), wheel (with delta and phase), key down and up (with key code, text and modifiers), focus in and out |
| host → editor | `ime { preedit?, commit? }` | Text from the input method editor (IME) used for languages such as Chinese and Japanese |
| editor → host | `caret { rect }` | Where the IME candidate window should appear, in points |
| editor → host | `cursor { shape }` | `default`, `text`, `pointer`, `crosshair`, `grab`, `grabbing`, `resizeH`, `resizeV`, `notAllowed` |
| host ↔ editor | `clipboard { read }` / `clipboard { write, items }` | The sandbox blocks the pasteboard, so Margin reads and writes it |
| host → editor | `suspend` / `resume` | The tab is hidden. On `suspend` the editor releases GPU memory and stops drawing. Margin shows the last frame and may end an idle process once its documents are saved |

Rules:
- Draw only when something changed: input, a tool call, a reload or a resize. A visible editor that has nothing new to show sends no frames and uses no CPU.
- Measured cost of a minimal egui and wgpu process on Metal: 33 MB footprint, 28 to 41 ms from launch to first frame when warm, under 1 ms per frame. Real editors add their document model and fonts on top.

### 3. Auto-saved agent edits (host policy, no new messages)

Agent edits apply immediately, and Margin saves them. Band's rule that an agent can't call save stays: tools marked `"agent": false` remain hidden. After each agent turn that changed the document, Margin itself sends `requestSave`. A file opened read-only is never saved.

Margin also hides tools by name: tools that open, save, export, create or switch documents, and tools that drive a window (names with `click`, `key`, `pointer`, `screenshot`, `ui` and similar words, or that start with `inspect`, `type`, `press`, `drag`, `scroll` or `focus`). An editor overrides the name rules per tool with `agent` in `tools.json`: `"agent": false` always hides the tool, and `"agent": true` always shows it, for a tool that works on the document model although its name looks like window driving (DeckCraft's `inspect_slide` and `type_text`). A tool without `agent` goes through the name rules.

To tell which tool calls change the document, Margin reads the standard MCP annotation `readOnlyHint` in `tools.json`. Every tool must set it. A tool without it counts as changing the document.

### 4. History (capability `history`)

Margin owns the list. The editor provides the markers and the undo.

| Direction | Message | Meaning |
|---|---|---|
| host → editor | `mark { id }` | Remember the current position in your undo stack under `id`. Margin sends this before the first tool call of each agent turn that changes the document |
| host → editor | `revertTo { id }` | Undo everything after mark `id`, as one step on the editor's own undo stack. This includes later edits by the person |
| editor → host | `edited { by: "user", summary, address? }` | The person changed the document. Sent after 2 s with no further edits, for example `{ summary: "Typed in What we agree on" }` |
| host → editor | `undoEntry { id }` | Capability `history.selective` only. Undo the agent turn that starts at mark `id` and keep everything after it. Answer `undoFailed { id, reason }` when it can't be done |

Without `history`, Margin keeps a copy of the file's bytes before each agent turn. Undo then means `reload { bytes }`, which is offered only while the person hasn't edited since. Restore to the opened version always works this way.

### 5. Context highlight (capability `highlight`)

| Direction | Message | Meaning |
|---|---|---|
| host → editor | `highlight { address, label }` or `highlight null` | Outline what the chat refers to, using the `context` and `context-line` tokens from the theme. Keep it on screen as the view scrolls |
| editor → host | `selection { ..., viewRect? }` | Optional: the selection's bounds in view points. This lets Margin place popovers next to it |

The editor draws the outline because only it knows how document units such as cells, slide points or a 3D projection map to pixels.

### 6. Theme tokens

`theme.tokens` adds `context` and `context-line` to Band's semantic colours. The values are in `DESIGN.md`.

### 7. File panels and file drops (capabilities `files` and `files.drop`)

An editor never shows a file panel of its own: it has no window to put one on. It asks Margin, which shows the macOS Open or Save panel as a sheet on its own window and hands back the chosen paths. The editor then reads and writes those files with the access its process already has.

| Direction | Message | Meaning |
|---|---|---|
| editor → host | `files/pick { doc, id, request: { kind, title?, filters?, directory?, fileName? } }` | Show a panel. `kind` is `open`, `openMany`, `folder` or `save`. `filters` is a list of `{ name, extensions }`, extensions lowercase without the dot. `directory` is where the panel starts; without it, it starts in the folder of the tab's file. `fileName` is a save panel's suggested name |
| host → editor | `files/picked { doc, id, paths? }` | The answer to `files/pick` `id`: the chosen paths, or no `paths` when the panel was cancelled or could not show |
| host → editor | `input` event `filesHovered { paths }` | Files from another app are held over the view, at the pointer's last position. An empty list means they left |
| host → editor | `input` event `filesDropped { x, y, paths }` | Files let go over the view at `x`, `y` in view points |
| editor → host | `dropRefused { doc, paths }` | Dropped files the editor does not take. Margin opens them as new tabs, as it opens files dropped anywhere else |

Rules:
- `files/pick` needs the `files` capability in `hello`. A request without it is answered cancelled.
- One panel at a time per document. A second `files/pick` while one is open is answered cancelled at once.
- A tab closed, or its document reopened, while its panel is open drops the answer.
- Filters apply as macOS allows: an Open panel greys out other types, a Save panel adds the first type's extension.
- Drops go to the editor only with the `files.drop` capability. Without it, files dropped on the editor open as new tabs, as before. With it, the editor gets them and answers `dropRefused` with those it has no place for; Margin opens those as tabs.
- Picks that would open, save as or create another document stay refused inside the editor and are answered cancelled without a panel, as "One file per tab" requires.

The child library does this for an egui editor. `run` gives each document's editor a `MarginFiles`, a non-blocking file service: `pick` and `save` return an id at once, the answer comes on a later pass through `take_answer`, and later requests wait in order. `save` writes the bytes to the chosen path before it answers. Dropped files arrive as egui's `raw.dropped_files` and `raw.hovered_files`; an editor's `before_input` removes the ones it does not take, and the library sends those back in `dropRefused`. Each ArtCraft extension wraps `MarginFiles` in a small adapter for its own app's file service (`craft::host::Files` at its own craft-libs rev, or the app's `Services`), because the apps pin different versions of those traits.

What each extension takes:

| Extension | Panels through Margin | Drops |
|---|---|---|
| PdfCraft | Fill & Sign's Choose photo, Insert image, stamps, a signature's picture, attachments, Snapshot's Save as image and data exports. Open, Save As, combining and creating PDFs from other files stay refused | On a dialog (Scan takes a photo) or the page grid; elsewhere the files go back to Margin |
| WordCraft | Insert › Picture (the picture goes in as its bytes), objects, fonts, recipient lists, sources. Open, Save As and Save as template stay refused | None |
| FigCraft | Place image and the other one-file picks; an export asks where to go with the Save panel. Panels for boards and design files stay refused | Pictures go on the board; boards and design files go back to Margin |
| GridCraft | Insert › Picture | None |
| DeckCraft | Insert › Pictures, audio and video. Open and theme picks stay refused | None |
| PhotoCraft | Place and the one-file tools; Export As and Layer › Export As ask where to go with the Save panel. Open, Save As and folder exports stay refused | None |

#### Imports by the agent

The agent never passes file paths to an editor. A surface editor that declares `imports` in its manifest (`EXTENSIONS.md`) gets one chat tool, `import_files { paths, into? }`, which Margin owns. Margin checks every path, and only then calls the editor's own import tool over the existing `tools/call` path, with absolute canonical paths. That tool is marked `"agent": false` in `tools.json`, so the agent and `margin call` cannot reach it.

The checks run in this order for each path. A relative path resolves in the document's folder, and an untitled tab needs absolute paths (`bad_path`). Margin canonicalises it, so `..` and symlinks cannot hide where it ends. A missing path, a folder or another thing that is not a regular file goes into `failed` with a reason and the other paths go on. The tab's own file and anything in Margin's data folder (`MARGIN_HOME`) refuse the whole call, naming the path, without asking. A file outside the document's folder makes Margin ask the person once for the call, in the chat's permission prompt, naming the count and the file names. A denied or dismissed prompt, or a tab with no chat to ask in, refuses the whole call and the editor is not called. The tool is not read-only, so Margin saves the document and records a history step after the turn.

### 8. Exports (capability `export`)

An editor can turn its document into other formats: a PDF of a deck, a PNG of a board, a web page of a sheet. The manifest lists the formats, the editor makes the bytes, and Margin writes the file. Margin has one export service (`crates/margin/src/export`), so the File menu, the chat tools and the `margin export` command all go through the same code. This section is the surface path. Component and web extensions export through an exporter module, see `EXTENSIONS.md`.

| Direction | Message | Meaning |
|---|---|---|
| host → editor | `export { doc, id, format, options? }` | Export the document to the manifest format `format` (an `id` from `exports`). The bytes of the format are not in the request. `options` holds the values of the format's declared options by option id. It is left out when the format declares none, so an older editor sees the message it always did |
| host → editor | `export { doc, id, format, options?, file, target }` | With `export.file`: as above, but the editor writes the export into `file` and sends no bytes. `target` is the path the file will be moved to. Both are left out for an editor that did not declare `export.file` |
| host → editor | `exportCancel { doc, id }` | Margin gave up on export `id`. Stop working. Margin removes `file`. Sent only to an editor that declared `export.file` |
| host → editor | `showExport { doc }` | The person chose File > Export. Show the editor's own export screen. Sent only to an editor that declared `export.screen`. Nothing is written and nothing in the document changes |
| editor → host | `exported { doc, id, error?, warnings, scriptHashes, written? }` | The answer to `export` `id`. The exported bytes follow (`bytesLen`). With `error`, nothing follows. `warnings` and `scriptHashes` may be left out when empty. `written: true` means the whole export is in the request's `file` and no bytes follow |
| editor → host | `exportProgress { doc, id, fraction?, detail? }` | Export `id` is still working. `fraction` is 0 to 1 when known, `detail` a short phrase. Margin restarts the export's timeout. Any editor may send it, with or without `export.file` |

Rules:
- Margin sends `export` only to an editor that declared `export` in `hello`, and only for a format id its manifest lists. Without the capability the export fails and no message is sent.
- The editor exports the document as it is in memory, unsaved changes included, and changes nothing: not its dirty flag, not its undo stack, and it sends no `save`. The file on disk stays as it is.
- `exported` may come after later messages. Margin matches it by `id`, as it matches `encoded`, so an editor can export on a worker thread.
- `warnings` are short sentences for the person, one for each thing that could not be exported faithfully ("The font Söhne is missing, so Helvetica was used."). Margin shows them unchanged.
- `scriptHashes` are Content-Security-Policy hashes (`sha256-<base64>`, from the text between the `<script>` tags) of the export's own inline scripts. Only an HTML export that needs a viewer script gives any.
- Margin writes the bytes to a temporary file in the target's folder and then renames it, so a failure leaves no partial file and an existing target keeps its bytes. The target is never the document's own file.
- The HTML rule. For a format whose `mediaType` is `text/html`, the bytes must be UTF-8. Margin inserts `<meta http-equiv="Content-Security-Policy" ...>` right after the `<head>` start tag, or right after the doctype when no `<head>` tag comes before other content. It sets `default-src 'none'`, allows `data:` images, media and fonts and inline styles, and allows scripts only by the hashes in `scriptHashes` (`'none'` without any). A browser that opens the file fetches nothing, runs no script from the document's content (inline handlers included) and runs only the editor's viewer scripts. Links still open when clicked. The editor writes no policy of its own. Margin also inserts `<meta name="viewport" content="width=device-width,initial-scale=1">` right after the policy when the page has no viewport `<meta>`, so editors need not write it and a page that has its own keeps it.
- The timeout (300 seconds, or the caller's) is the longest wait with no news. Each `exportProgress` for the request starts it again, so a long export that keeps reporting is not cut off. An editor that is silent for the whole timeout is not waited for, and the export fails with `timeout`. An editor that sends no progress sees the old rule, a limit on the whole export.
- File exports (`export.file`). A video can be larger than a control message (64 MiB, `MAX_MESSAGE`), so an editor that declares `export.file` does not send the bytes. Before it asks the editor, Margin checks the target as for any export (a refused target never starts a long export) and picks a hidden name in the target's folder, `.<target name>.margin-export-<random>`, so the last step is a rename on the same volume. Nothing exists at that path yet. Margin puts it in `file` and the final path in `target`, so the editor can refuse a target that is one of its own source files by answering `exported` with an error and a sentence for the person. The editor writes the whole export into `file` and answers `exported { written: true }`. Margin then checks that the file exists, gives it the target's name (replacing the target only with `overwrite`) and reports the file's size. For a page format, Margin reads the file back to put its policy first in the head and writes the page anew. The editor is not sandboxed yet, so it writes `file` itself.
- Cancel and clean-up. When the timeout passes, Margin sends `exportCancel` and removes `file`. It also removes `file` when the editor answers an error, when the move fails and when the editor process dies. An existing target keeps its bytes and modification time on every one of those. An editor that answers after a cancel is ignored.
- Options. A format may declare `options` in the manifest (see "Manifest" in `EXTENSIONS.md`). Margin checks the values before it sends `export`: it fills the defaults, refuses an unknown option id or a value of the wrong type or outside `min`, `max` or `choices` with `not_supported`, and accepts a string that parses as the declared type, because the command line sends strings. The `options` object of `export` then has every declared option. It is left out of the message when the format declares no option.
- The export screen. `export.screen` is a capability like `export`. The manifest of the editor says `"exportScreen": true`, and while the process has not started (a tab that shows its Preview) that flag decides. Once the process runs, its `hello` decides, so an editor whose process did not declare `export.screen` keeps the formats submenu. With the screen, File > Export is one item, "Export...". For a tab that shows its Preview, Margin switches the tab to Edit and starts the editor, and sends `showExport` after `ready`. The chat tools and `margin export` do not use the screen. They still call `export` with the format and options.

The core's error kinds are `not_supported` (no such format, or the editor declares none), `file_exists`, `bad_path` (the target is the document's own file, or its folder does not exist), `export_failed` (the editor answered an error), `timeout` and `not_running`.

A manifest entry (see "Manifest" for the field):

```json
"exports": [
  { "id": "pdf", "label": "PDF", "extension": "pdf", "mediaType": "application/pdf" },
  { "id": "page", "label": "Web page", "extension": "html", "mediaType": "text/html" }
]
```

`margin-editor` does this for an egui editor. `Editor::export(&mut self, format)` returns `Exported { bytes, warnings, script_hashes }` or an error string, and the default returns an error. `export_job` takes a snapshot and returns a job that runs on a worker thread, as `encode_job` does. `export_job_with` and `export_with` take the options as a JSON object and default to `export_job` and `export`, so an editor that implements only the old methods still exports and ignores options. `show_export` runs on `showExport`. An editor that implements it declares `CAP_EXPORT_SCREEN` in `Options::capabilities` (or calls `Options::with_export_screen`), and an editor that does neither declares no `export.screen`. The library declares `export` in `hello`. `script_hash(script)` computes the hash of an inline script.

An egui editor that exports into files implements `Editor::begin_export(ExportRequest { id, format, options, file, target })`, which returns `Some(Ok(()))` when the export started, `Some(Err(sentence))` to refuse it, and `None` (the default) when the editor has no file exports, so the bytes path runs. The library then calls `Editor::poll_export(id)` about every 200 ms from its tick and sends `exportProgress` for `ExportStatus::Running(fraction)`. `ExportStatus::Written(warnings)` is answered as `exported { written: true }` and `ExportStatus::Failed(sentence)` as an error. `Editor::cancel_export(id)` runs on `exportCancel`, and the library sends nothing more for that id. The editor calls `Options::with_export_file()` to declare `export.file`. The library adds no dependency to do this. An egui editor that answers a bytes-path result over 64 MiB (an `export`, `save` or `encode` result) sends the same message with an `error` sentence and no bytes, and keeps running. An editor whose exports can pass that size declares `export.file`.

An editor that lists its commands to the agent (`command_list`) marks the ones Margin blocks with `margin_editor::commands::mark_blocked`. A blocked row keeps its `id` and `label` and gets `enabled: false`, `blockedBy: "margin"`, a `reason` and, for an export command, `instead: "export_document"`. With `enabled_only` the blocked rows are dropped. `commands::export_refusal()` is the sentence an editor answers when the agent runs a blocked export command anyway. It names `export_formats`, `export_document` and File > Export. A command that brings files into the document (`Blocking::BlockedImport`) gets `instead: "import_files"` the same way, and `commands::import_refusal()` is the sentence for it. It names `import_files` and the tab's Import button.

## Manifest

`margin-extension.json` has the same fields as Band's `band-extension.json`, plus the executables:

```json
{
  "id": "gridcraft",
  "name": "GridCraft",
  "version": "0.20.0",
  "marginApi": 1,
  "contributes": {
    "fileEditors": [{
      "id": "sheet",
      "label": "GridCraft",
      "selector": ["*.xlsx", "*.csv"],
      "default": true,
      "binary": true,
      "tools": "tools.json",
      "executable": { "macos-arm64": "bin/gridcraft-margin", "macos-x64": "bin/gridcraft-margin-x64" }
    }]
  }
}
```

`binary` keeps Band's meaning: the file is binary, not text.

`textStyle` (Margin's addition, optional, `"code"`, also when missing; `"prose"` from an older extension is accepted and means `"code"`) belongs to editors of text formats, which a component or web extension declares with `"text": true`. It says how the core's text editor shows the source of the editor's files: code with line numbers and indent guides. An editor of a component or web extension that has a rendered view (blocks or a page) also gets Show Source in the View menu, which reads "Show <label> Source" with the editor's `label`. `designs/EXTENSIONS.md`, "Text formats", has the rules. An older Margin ignores the field.

A `contributes.languages` entry may list `aliases`, other names a fenced code block can use for the language, such as `["shell", "console"]` for `bash`. Aliases are lowercase. A fence's name matches a language id first, then an alias, then a file extension of the language. An older Margin ignores the field.

`writes` (Margin's addition, optional) lists the selectors of the formats the editor can write. A file of another type it opens is saved as `<name>.<first of these>` next to it, and the tab moves to that file. FigCraft opens `*.jam` and `*.fig` but writes only `*.figcraft`.

`opensPath` (Margin's addition, optional, `true` or `false`) is for a surface editor that opens a file too large to pass through the control channel, such as a video, and has `writes`. A file of a type the editor opens and does not write opens by path:

- `init` carries `file.path` and no bytes (`bytesLen` 0). The editor opens the file itself, from the path.
- The core never reads the file, not when the tab opens, not when the file changes on disk and not when the tab saves. It tells a change by the file's modification time, size and identity. For a clean tab a change sends `reload` with no bytes, and the editor opens its file again from the path it has. For a tab with unsaved edits it only flags the change, as it does for any file.
- The core keeps no copy of the file, and the file never goes into the history. The tab's history holds what the editor writes, which is the project in a type listed in `writes`.
- A save writes the bytes the editor sends to `<name>.<first of writes>` next to the file, in a name nobody uses yet (`<name> 2.<ext>` when that one exists), and the tab, its chat and its history move there. The file it came from stays as it was.
- A file of a type in `writes` (the project the editor saved) opens with its bytes as any file does, so `init`, `reload` and the saves of a tab that moved to its project follow the usual path. A restored copy of unsaved changes also arrives as bytes, whatever the file's type.

An editor with `opensPath` must open a file from `file.path` when `init` or `reload` has no bytes. The field is ignored for an editor that is not a surface editor and for one with no `writes`. An older Margin ignores it and sends the bytes, which a file over 64 MiB cannot do.

`create` (Margin's addition, optional) lists the file types the editor creates. Each one is an entry in the "+" menu after the last tab, which ⌘N also opens:

```json
"create": [
  { "label": "Board", "extension": "figcraft", "template": "templates/board.figcraft" },
  { "label": "Notes", "extension": "txt", "init": "empty" }
]
```

- `label` is what the menu says. `extension` is the new file's type, without the dot, and must be one the editor opens; an entry for another type is skipped.
- `template` names a file in the extension's folder. A new file is a copy of it.
- `"init": "empty"` instead makes a new file with no bytes. The editor then gets zero bytes in `init` and must open them as a new, empty document of the type. The first save writes the real format.
- An entry needs one of the two. One with neither, or with a template that is missing, is skipped with a warning.
- `group` (optional) is the label of a submenu the entry sits in, for example "Code file". `order` (optional, a number, 1000 when missing) places the entry: entries sort by `order`, then by load order, and one without `order` comes after the others. An older Margin ignores both.

`contributes.fileTypes` (Margin's addition, optional, at the extension level) says how the core labels the types an extension opens, and others it only names:

```json
"fileTypes": [
  { "selector": ["*.xlsx", "*.xls", "*.csv"],
    "badge": { "letter": "X", "color": "#1d7f45" },
    "category": { "label": "Spreadsheets", "order": 60 } }
]
```

`selector` has the syntax of a file editor's. `badge` is the tab's and start screen's coloured letter (one or two characters, `#rrggbb`), and `category` is the start screen chip (`label`, `order`, and `inSentence` for the drop area's sentence). A badge that is not valid is dropped with a warning. A type without a badge has the neutral one ("F", `#6e7781`), and a type without a category is under "Other". An entry may name a type the extension does not open. It is display only and never routes a file. `designs/EXTENSIONS.md`, "File types", has the precedence when extensions disagree. An older Margin ignores the field.

A surface editor may set `"preview": true`. For its types that have a `media` kind in `fileTypes`, the tab then opens in the core's media preview, with Preview and Edit in the tab bar, and starts the editor only when the person picks Edit or something needs it. The protocol does not change: the process is started later with the same `hello` and `init`, and the editor never learns that its tab was in Preview. When the tab goes back to Preview the core sends `encode` and shows the bytes in the reply. `designs/EXTENSIONS.md`, "An editor with a preview", has the rest.

Three more fields belong to the media preview's types, and `designs/EXTENSIONS.md`, "File types", describes them: `media` (`image`, `video` or `audio`), `magic` (alternatives of tests on the first bytes, each `{ "offset", "hex", "mask" }` or `{ "xmlRoot" }`) and `noEditorDetail` (the no-editor card's line, which also adds "Open with default app"). An older Margin ignores them.

Choosing an entry shows the macOS Save panel with `Untitled.<extension>`, writes the new file there and opens it in a new tab with its own chat. A name typed without the extension gets it. Cancel creates nothing. A tab is always a file on disk, so auto-save and history work from the first agent turn.

## Catalog

Margin installs extensions from a catalog: one `index.json`. When `catalog_url` is set in Margin's `settings.json`, Margin reads that address only, with no fallback. Without it, Margin reads `https://github.com/amirilovic/margin/releases/download/extensions/index.json` first. If GitHub can't be reached or answers an error (a private repository answers 404), it reads `catalog/index.json` next to `Margin.app`, when that file exists. Outside an app bundle, a source tree with `dist/catalog/index.json` uses that file alone. The first address that answers wins, and the archives come from the same place, because archive URLs in `index.json` are relative to it. The read runs in the background, with a 30 second limit for `index.json`, so the window never waits for it. Installed extensions keep working when no address answers. Settings > Extensions and the card of a file with no editor then say that Margin can't load the extension catalog and offer Retry. `file://` and `https://` URLs work; plain `http://` is refused, because the checksums come from the catalog itself. Margin fetches nothing but these addresses and the archive URLs in the catalog.

```json
{
  "catalogVersion": 1,
  "extensions": [{
    "id": "gridcraft",
    "name": "GridCraft",
    "version": "0.20.0",
    "description": "Spreadsheets with formulas, charts and pivot tables.",
    "selector": ["*.csv", "*.xlsx"],
    "create": [{ "label": "Spreadsheet", "extension": "xlsx" }],
    "platforms": {
      "macos-arm64": {
        "url": "gridcraft-0.20.0-macos-arm64.tar.gz",
        "sha256": "9f2c…",
        "size": 48213077
      }
    }
  }]
}
```

- `fileTypes` is the manifest's list, copied as it is, and each `create` entry also carries `group` and `order` when the manifest has them. Margin draws the badge and chip of a file of a type that is not installed from it. An entry without `fileTypes`, from an older catalog, gets the neutral badge.
- `selector` is every selector of the extension's file editors, and `create` their `create` entries without the template. Margin shows them before the extension is installed: the install card for a file it opens, and "More" in the "+" menu.
- `id` and `version` become folder names, so they may hold only letters, digits, `.`, `-`, `_` and `+`, and must not start with a dot. An entry with another id or version is skipped.
- `platforms` has one archive per platform key, the same keys as the manifest's `executable`. An extension with no archive for this Mac is left out. `url` is absolute or relative to the catalog's URL. `size` is the archive's size in bytes, shown on the install card.
- `source` is the fingerprint CI writes for an entry: the sha256 of `git ls-tree -r HEAD -- extensions/<name>` at the commit that published it, without `*.md` paths. The job compares it with the same fingerprint at a later commit to tell whether an extension's files changed under the same version. Margin ignores it.
- The archive is a `.tar.gz` of the extension folder: `margin-extension.json` at its root, `tools.json`, the templates the `create` entries name, and the executables the manifest names for that platform.

Installing checks the archive's sha256 against the catalog, unpacks it into a temporary folder inside the install folder, loads the manifest and checks that the id matches and the executable is there, and only then moves the folder to `~/Library/Application Support/Margin/extensions/<id>/<version>/`. A failure at any step leaves nothing installed. At start Margin loads the highest version of each installed extension.

Settings › Extensions lists the catalog's extensions with Install, Update and Remove. Margin reads the catalog again when Settings opens, once a day, and before `margin extensions` lists or installs (unless it was read in the last minute), and updates nothing on its own. Versions compare number by number (0.10.0 is above 0.9.0; 1.0.0-beta is below 1.0.0). Update installs the catalog's version next to the installed one, with the same checks, and deletes the older version folders only once the new one is in place, so a failed or cancelled update leaves the installed version as it was. A tab open in an updated extension moves to the new version's editor at its next idle moment: with no unsaved edits, no save waiting and no agent turn running. It reads the file from disk again and keeps its chat.

When more than one editor opens a file type (an extension and a built-in editor, or two extensions), `opens_with` in `settings.json` maps the file extension to the editor id that opens new tabs of that type, for example `{"rtf": "wordcraft.document"}`. Built-in ids are `markdown`, `html`, the code languages and `preview`. Without a choice, an extension editor wins over a built-in one, and the media preview only shows files no editor claims.

`scripts/package-extensions.sh` builds extensions into archives and an `index.json` in `dist/catalog/`. CI publishes the catalog. After every push to `main` whose CI passed, the `publish-extensions` job (`scripts/ci/publish-extensions.sh`) compares each extension's version in `extensions/*/margin-extension.json` with the published `index.json`, and builds and uploads the ones that are new to the GitHub release with the fixed tag `extensions`. The release is a prerelease and never the repo's latest release, and its `index.json` is at `https://github.com/amirilovic/margin/releases/download/extensions/index.json`. The job publishes one extension at a time: it uploads that extension's archives first, then replaces `index.json` with one that lists it, so the catalog never names an archive that is missing. A failed or cancelled run keeps what it published, and the next run continues with the rest. It never replaces or deletes a published archive. An extension whose tracked files changed (Markdown files excluded) but whose version did not fails the job and names the extension, so a change to an extension needs a version bump. A version below the published one fails too.

## One file per tab

A tab is an editor for one file, and Margin owns the tabs, files and the agent. An editor shows that file and nothing of the app around it: no document tabs, home or start screen, file menus, title bar, or built-in AI agent. It must not create, open, switch or close documents of its own, however that is asked for (menus, shortcuts, start screen, templates, drops, commands from input). FigCraft does this with an embedded editor option carried as a patch (`extensions/figcraft/vendor/PATCHES.md`): its commands for files, tabs and windows are refused, and the chrome is not drawn.

Margin keeps its own shortcuts. A key bound to a window-wide Margin action (⌘S, ⇧⌘S, ⌘N, ⌘O, ⌘W, ⌘Q, ⌘Y, ⌘1 to ⌘9, and any later one without a key context) is handled by Margin and never sent to the editor, neither its `keyDown` nor its `keyUp` (`margin_owns` in `crates/margin/src/extensions/view.rs`). Every other key goes to the editor, including keys a Margin text field binds in its own context. Tab and Shift+Tab go to the editor too: the editor view has the key context `ExtensionEditor`, where they are bound to actions that forward them, so the window's focus cycling (gpui-component's `Root`) never takes them. The File menu runs Margin's actions directly. Edit and View items (Undo, Redo, Cut, Copy, Paste, Delete, Select All, Find, Find Next, Find Previous, Zoom In, Zoom Out, Actual Size) reach an extension editor as the key events it already handles (⌘Z, ⇧⌘Z, ⌘X, ⌘C, ⌘V, Delete, ⌘A, ⌘F, ⌘G, ⇧⌘G, ⌘=, ⌘-, ⌘0), so a menu item and its key do the same thing. Those keys are bound only inside editors, never window-wide, so `margin_owns` does not take them.

Every write of the file has a history step. The person's saves, the agent's turns and the unsaved edits a turn's save writes all record one, and `History::breaks` lists any write that has none.

## Requirements for every editor

Required:
1. Implement Band's `Editor` trait: `open`, `is_open`, `reload`, `is_dirty`, `take_save_request`, `save`, `save_answered` and `mcp`. `save` encodes the format the file was opened in.
2. Run an MCP server for the open document, and ship `tools.json` generated from its `tools/list`. Mark `"agent": false` on save and open tools. Set `readOnlyHint` on every tool.
3. Speak the native transport: handshake, `doc` ids, frames into the given surfaces, input, IME, cursor and clipboard. Draw only on change.
4. Run sandboxed. The editor reads only its own bundle, makes no network connections, and gets file bytes only through the protocol.
5. Release GPU memory on `suspend`, and save cleanly before Margin ends the process.

Recommended:
- `selection()` with addresses the editor's own tools accept. All five ArtCraft editors already have this.
- Capability `highlight`.
- Capability `history`. It is needed for per-step Undo after the person has typed.
- `set_theme`, so the editor follows Margin's light and dark mode. Only FigCraft and VectorCraft do this today.

Optional:
- `history.selective`, `edited` reports, and `viewRect` in the selection.

## How the ArtCraft editors stand today

| Editor | Selection | MCP tools in the web build | Theme | Native transport |
|---|---|---|---|---|
| GridCraft | yes | yes, 21 tools | no | no |
| WordCraft | yes | yes | no | no |
| DeckCraft | yes | yes | no | no |
| FigCraft | yes | yes, 19 tools | yes | no |
| VectorCraft | yes | none (its MCP server doesn't build for wasm) | yes | no |

None of them has `highlight`, `history` or the native transport yet. I haven't checked whether their tools set `readOnlyHint`, because `tools.json` is generated at build time. VectorCraft's MCP server may build natively, since its wasm blocker is a file write that the format crate leaves out on wasm.

## Open questions

1. How to pass the Mach port: a rendezvous through a bootstrap name, or a port inherited at spawn. Chromium's `MachPortRendezvous` is the reference.
2. GPUI's `surface()` accepts only NV12 pixel buffers. BGRA needs PR #61291 or a small patch to GPUI.
3. ~~Linux and Windows surfaces~~ Done: shared D3D handles on Windows, dma-buf or memfd descriptors on Linux (see the surface channels above).
4. Whether one process per editor type is enough isolation, or whether a crash in one tab should take down only that tab.
