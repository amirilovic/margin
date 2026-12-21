# Margin editor protocol

Status: draft, 2026-12-21. This is a proposal. Nothing in it is built.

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
- **Handshake:** Margin sends `hello { api: "margin-1" }`. The editor answers `hello { api: "margin-1", capabilities: [...] }`.
- **Several documents per process:** one process serves every open tab of its editor type. Every message carries `doc`, a string id that Margin assigns in `init`. Band's messages are unchanged apart from this field.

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
3. Linux and Windows surfaces (dmabuf, shared D3D handles). GPUI has no external-surface path on those platforms yet.
4. Whether one process per editor type is enough isolation, or whether a crash in one tab should take down only that tab.
