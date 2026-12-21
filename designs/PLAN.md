# Margin build plan: steps 1 to 3

This file is the source of truth for the first implementation round. Read it with `DESIGN.md` (look and UI model), `PROTOCOL.md` (editor protocol) and the PNG mockups in this folder.

## Product model, in short

- One tab is one file. There is no file tree and no folder view.
- Each tab has its own chat with one ACP agent. Tabs never share a chat.
- Tabs sit in the title bar, next to the window controls. There is no status bar.
- Agent edits apply at once. There are no diff views and no Accept or Reject buttons. The person sees history and can undo any agent turn.
- Built-in editors (Markdown, code) are GPUI views. Other formats come from extension processes that render into IOSurfaces (step 4 and later, not in this round).

## Shared technical decisions

- macOS on Apple silicon only for now.
- GPUI from crates.io: `gpui = "=0.3.0"` and `gpui_platform = "=0.3.0"` with the `runtime_shaders` feature. This Mac has no Metal toolchain, so offline shader compilation fails.
- UI components: `gpui-component = "1.1.0"`, which pins the same `gpui =0.3.0`.
- ACP: the `agent-client-protocol` crate. MCP: the `rmcp` crate.
- Shared dependency versions live in `[workspace.dependencies]` in the root `Cargo.toml`. Add new shared ones there.
- Gates for every task: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --workspace`.
- No `unwrap`, `expect` or `panic!` outside tests.
- Disk is tight (about 40 GB free). Build debug only, unless a measurement needs release. Do not keep extra target folders.

## Steps and tasks

| Task | Branch | Step | Starts |
|---|---|---|---|
| T1 Surface spike | `spike/surface` | 1 | now |
| T2 App shell and built-in editors | `app/shell` | 2 | now |
| T3a Agent core (ACP, MCP, history), no UI | `agent/core` | 3 | now |
| T3b Chat UI per tab | `app/chat` | 3 | after T2 and T3a are merged |

Each task works in its own git worktree on its branch, commits there and reports to the coordinator. The coordinator reviews and merges into `main`. There is no remote.

---

## T1 Surface spike (step 1)

Goal: prove that a child process can draw an egui UI into IOSurfaces that a GPUI window shows and drives, with input and IME, at low cost. If this fails, Margin falls back to webviews for extension editors, so this task reports honestly what works and what does not.

Where: `spikes/surface/`, a crate with two binaries, `surface-host` (GPUI) and `surface-child` (egui on wgpu, no window). Keep the transport and rendering code in modules that can later move into a `margin-editor` crate (child side) and the app (host side).

Scope:

1. Child renders offscreen with `egui_wgpu` into Metal textures backed by IOSurfaces the host created (`newTextureWithDescriptor:iosurface:plane:` and wgpu's hal `texture_from_raw`, or equivalent). Content: an egui panel with a button and counter, a single-line and a multi-line text field, and a long scrolling list.
2. Host shows the frames with GPUI's `surface()` element. Check whether gpui 0.3.0 paints BGRA `CVPixelBuffer`s. If it only takes NV12, port zed PR #61291 (BGRA support) by vendoring the patched crate under `vendor/` and using `[patch.crates-io]` in the root `Cargo.toml`. Record exactly what was patched.
3. Transport per `PROTOCOL.md` section 1: a Unix socket on fd 3, 4-byte little-endian length plus JSON. Surfaces travel as Mach ports. Pass a bootstrap Mach port to the child at spawn (as Chromium's MachPortRendezvous does), then send IOSurface ports over it. If that cannot work, use `IOSurfaceCreateXPCObject` over an anonymous XPC connection and document why. Global IOSurface IDs (`kIOSurfaceIsGlobal`) are only acceptable as a clearly marked temporary step.
4. Messages: `hello`, `init {view, surfaces}`, `resize`, `frame {surface, damage}`, `frameDone`, `input {events}` (mouse move, down, up, scroll, key down and up with modifiers, text), `ime` (composition from GPUI's input handler on the host), `caret`, `cursor`, `suspend`, `resume`. Two surfaces, so the child draws into one while the host shows the other.
5. The child draws only when input, a resize or an egui repaint request needs it.
6. If the child exits, the host shows a stopped state with a Restart button that spawns it again.

Acceptance scenarios:

- Given the host is started, when it spawns the child, then the first frame shows within 100 ms on a warm start.
- Given the child UI is shown, when the person clicks the button, then the counter goes up, and hovering changes the cursor over the text field to an I-beam.
- Given the text field has focus, when the person types, uses Option+e then e, and uses the Japanese IME, then the composed text (é, kana and kanji) lands in the field and the IME candidate window sits at the caret.
- Given the window is resized or moved to another display scale, then the child re-renders at the new size and scale with no blur.
- Given nothing changes for 10 s, then both processes use 0% CPU.
- Given the child is killed, then the host shows the stopped state, and Restart brings it back.

Report in the notes folder: footprint of both processes, first-frame time, frame time, what was patched in GPUI, and a screenshot. Stretch goal only after all scenarios pass: show DeckCraft (`deckcraft-ui-egui` from github.com/storytold/deckcraft) instead of the demo UI.

---

## T2 App shell and built-in editors (step 2)

Goal: Margin as a plain editor for Markdown and code, laid out exactly as the mockups, with no agent yet.

Where: `crates/margin`, binary `margin`.

Scope:

1. Window per `DESIGN.md` and screens 01, 05 and 09: transparent title bar with the tabs next to the traffic lights, editor area on the left, the chat panel area on the right with a draggable split. No status bar, no file tree. In this task the chat panel is an empty panel of the right width and colours, with a one-line placeholder; T3b fills it. Each tab owns its own chat panel state, so switching tabs switches the panel.
2. Tabs: one tab per file. Opening a file that is already open focuses its tab. Close with ⌘W, with a save prompt when the file has unsaved changes. Reorder by dragging. ⌘1 to ⌘9 switch tabs.
3. Open with ⌘O, by dropping files on the window, from command-line arguments (`margin a.md b.rs`) and from macOS open-document events if gpui 0.3.0 exposes them. New Markdown file with ⌘N. Save with ⌘S, Save As with ⇧⌘S.
4. First-launch screen (screen 05) when no tab is open: Open file, New Markdown file, the drop zone. Leave out the default-agent control; T3b adds it.
5. Built-in editors, chosen by file extension through a small registry that step 4 will extend:
   - Markdown (`.md`, `.markdown`): gpui-component's multi-line editor with Markdown highlighting, soft wrap and a readable line width. Match screen 01 as closely as the component allows. Source editing with styled headings is acceptable for this step; note any gap.
   - Code: gpui-component's code editor with tree-sitter highlighting and line numbers, at least for Rust, TOML, JSON, JavaScript, TypeScript, Python and shell (screen 09).
   - Other UTF-8 text: plain text editor.
   - Anything else: a quiet placeholder that says no editor is installed for that file type yet.
6. Each editor reports dirty state (shown in its tab), and exposes its current selection and text so T3a can read and edit it through a trait. Keep that seam narrow: get the text, replace a range, get the selection.
7. File watching: when the file changes on disk and the tab is clean, reload it. When the tab is dirty, show a quiet banner that offers Reload or Keep mine.
8. Light and dark follow the system appearance. Colours, type and spacing come from the tokens in `DESIGN.md`.
9. Restore the open tabs on relaunch.

Acceptance scenarios:

- Given Margin starts with no tabs, then the first-launch screen shows, in light and dark, matching screen 05 without the agent control.
- Given a Markdown file is open, then the window matches screen 01 apart from the chat content: tabs in the title bar, editor left, chat panel right, no status bar.
- Given a `.rs` file is open, then it shows with syntax highlighting and line numbers as in screen 09.
- Given a file is edited, then its tab shows the dirty mark, ⌘S writes it, and the mark clears.
- Given a dirty tab, when the person presses ⌘W, then a prompt offers Save, Don't save and Cancel.
- Given an open clean file changes on disk, then the tab reloads within 1 s.
- Given `margin notes.md` while Margin runs, then the file opens as a new tab in the running window (or focuses its tab).
- Given an `.xlsx` file is opened, then the tab shows the no-editor placeholder.

Evidence: screenshots of the four states above in light and dark in the notes folder.

---

## T3a Agent core (step 3, no UI)

Goal: everything the per-file chat needs except its UI. A command-line tool drives it end to end, so T3b only adds views.

Where: `crates/margin-agent` (library) and `crates/margin-agent-cli` (binary for development and tests). No GPUI dependency in either.

Scope:

1. ACP client on `agent-client-protocol`: spawn the agent, `initialize`, advertise the client file-system capabilities, `session/new` per file with cwd set to the file's folder and Margin's MCP server for that file in `mcpServers`, `session/prompt`, stream `session/update` (message chunks, thoughts, tool calls and their status, plans) as typed events, `session/cancel`, model selection as the agent offers it, and `session/load` to resume a file's chat when the agent supports it.
2. Agent registry: the known ACP agents and how to start each (Claude Code through its ACP adapter, Codex, Gemini CLI, OpenCode, Goose; check each project's current command), detection of which are installed, and extra agents from a config file. One agent process serves several sessions when the agent supports it.
3. Per-file MCP server on `rmcp`, reachable only by that file's session (localhost HTTP with a per-session token, or a stdio shim). It exposes the open document's tools through a trait, roughly `EditorTools { tools() -> Vec<Tool>; call(name, args) -> Result<Value> }`. Ship a `TextDocumentTools` implementation for the built-in editors: read the whole text or a line range, replace exact text (old and new, failing when the old text is not unique), insert at a line, and read the person's current selection. Tool-list filtering as described below, so extension editors can reuse it.
4. Write guard. A client `fs/write_text_file` to the open document's path becomes an edit of the in-memory document, not a direct disk write. Other paths follow the permission policy. `session/request_permission` is answered by a policy object; the CLI auto-allows edits to the document and rejects the rest. After every turn, if the file on disk changed outside Margin (for example through the agent's shell), reload it and record it as part of that agent turn.
5. Turns and history: before each prompt, snapshot the document bytes as a mark. After the turn, save the document (auto-save) and record a history entry: id, time, by agent or person, one-line summary. Undo of a turn reverts to its mark and is itself a history entry. History lives on disk under `~/Library/Application Support/Margin/history/`, keyed by the file path, capped at 50 entries per file.
6. Chat persistence: the transcript and the ACP session id per file, so reopening the file shows the same chat and resumes the session when the agent supports `session/load`.
7. A fake ACP agent binary in the repo for tests, so `cargo test` runs without network or credentials.

Tool filtering for editor tools (used now for built-in editors, later for extensions):

- Hide tools marked `"agent": false`.
- Hide tools that open, save, export, create or switch documents, and tools that drive a window (click, key, pointer, UI inspection, window screenshots).
- Fill `doc` and `document` arguments from the session and drop them from the schema the agent sees.

Acceptance scenarios:

- Given the fake agent, when `margin-agent-cli --agent fake --file notes.md "add a summary heading"` runs, then the fake agent's edit arrives through Margin's MCP tool, the file on disk has the change after the turn, and history has one agent entry.
- Given that turn, when `margin-agent-cli --file notes.md --undo` runs, then the file bytes equal the snapshot exactly and history has an undo entry.
- Given the agent writes the open file with `fs/write_text_file`, then the change goes into the document and is saved once at the end of the turn.
- Given the agent changes the file through its shell during a turn, then after the turn the change is picked up and recorded in that turn.
- Given two files, then each gets its own session and MCP server, and tools of one cannot reach the other.
- Given Claude Code's ACP adapter is installed, when the same CLI runs with `--agent claude-code`, then the real agent edits a Markdown file end to end. Record the transcript in the notes folder.
- Given a file with a saved chat, when the CLI resumes it, then the transcript is restored and, with an agent that supports it, the session continues.

---

## T3b Chat UI per tab (step 3, after T2 and T3a)

Goal: the chat panel of each tab, built on T3a. The brief is written when T2 and T3a are merged. Expected scope: messages and tool-call rows, the Edited card with History and Undo ⌘Z, the composer with the agent and model dropdown (agent icon and model name only) and its picker popover (screen 03) with "Make this the default for files I open next", the History popover from the title-bar clock (⌘Y, screen 06), the "In chat" context outline for the person's selection, and the default-agent control on the first-launch screen.
