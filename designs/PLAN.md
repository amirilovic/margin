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
- Web content (the HTML editor, and later any extension that needs a page) uses the system web view, as Tauri does: WKWebView on macOS, WebView2 on Windows, WebKitGTK on Linux, through the `wry` crate where it fits. Margin does not bundle or download Chromium (no CEF). On macOS the web view is attached through GPUI's native view support, which composites it below GPUI's layer so Margin's popovers draw over it. Platform code stays behind one small Margin type, so another platform adds its own back end without touching the editor. On Linux the core links no GTK, so WebKitGTK runs in a helper process (`crates/margin-webview`, plan A of `spikes/linux-webview/README.md`) that draws offscreen into shared memory, and the page is a GPUI image, so Margin's popovers cover it as on macOS.
- Disk is tight (about 40 GB free). Build debug only, unless a measurement needs release. Do not keep extra target folders.
- One shared Cargo build directory for every worktree: set `CARGO_BUILD_BUILD_DIR` to one folder that every worktree shares (the main checkout's `target`, for example) and `CARGO_INCREMENTAL=0`, and leave the target directory at the worktree's own `target` (it then holds only final binaries). Do not clone the target folder and do not pass `--target-dir`. Cargo locks the build directory, so builds from different worktrees run one after another; wait for the lock rather than working around it. Hashes under `target/debug/build/<package>/` change whenever features or dependencies change (`cargo build` and `cargo test` turn gpui's `test-support` on and off, the `capture` feature does too, and every added dependency changes the graph), and Cargo never deletes old ones, so the coordinator runs `scripts/sweep-build.sh` after merges. When a task merges, its worktree and its `target` are removed. Cargo names the workspace's own crates by their path inside the repo, so a worktree can reuse another worktree's build of `margin`, `margin-agent` or `margin-editor-protocol` when its own sources are older: errors about code that is plainly in your tree, or tests that run old code, mean this. Before a build that matters (gates, captures, evidence), run `find crates editors -name '*.rs' -path '*/src/*' -exec touch {} +` in your worktree.

## Steps and tasks

| Task | Branch | Step | Starts |
|---|---|---|---|
| T1 Surface spike | `spike/surface` | 1 | now |
| T2 App shell and built-in editors | `app/shell` | 2 | now |
| T3a Agent core (ACP, MCP, history), no UI | `agent/core` | 3 | now |
| T3b Chat UI per tab | `app/chat` | 3 | after T2 and T3a are merged |
| T4 Board editor (FigCraft boards) | `ext/boards` | 4 | after T3b is merged |
| T5 Board tab shows one file, no FigCraft chrome | `ext/boards-chrome` | 4 | after T4 is merged |
| T6 WordCraft documents | `ext/wordcraft` | 4 | with T5; final checks after T5 is merged |
| T7 GridCraft spreadsheets | `ext/gridcraft` | 4 | with T5; final checks after T5 is merged |
| T8 DeckCraft presentations | `ext/deckcraft` | 4 | with T5; final checks after T5 is merged |
| T9 App bundle, icon and extensions installed on demand | `app/install` | 5 | after T5 is merged; final checks after T6 to T8 |
| T10 Chat polish: working dots and collapsed tool calls | `app/chat-polish` | 3 | now |
| T11 Markdown block editor, rendered and editable | `app/markdown-blocks` | 2 | now |
| T12 Settings dialog, and a simpler agent picker | `app/settings` | 5 | now |
| T13 Zoom the whole window with ⌘+ and ⌘− | `app/zoom` | 5 | now |
| T14 Preview images, video and audio when no editor is installed | `app/media-preview` | 2 | now |
| T15 PdfCraft: PDFs in a tab | `ext/pdfcraft` | 4 | now |
| T16 HTML editor: rendered page with an inspector, and source | `app/html` | 2 | now |
| T17 Mermaid diagrams in Markdown | `app/mermaid` | 2 | now |
| T18 File panels and file drops for extensions, from the host | `ext/file-picker` | 4 | now |
| T19 Add and remove rows and columns in Markdown tables | `app/md-tables` | 2 | now, alongside T17 |
| T20 Start screen with recent files, and a chat that points to agent settings | `app/start-screen` | 5 | now |
| T21 Settings › Extensions: install, update and remove extensions | `app/settings-extensions` | 5 | now |
| T22 New files open at once, untitled, and ask where to save on the first save | `app/untitled` | 2 | now |

Each task works in its own git worktree on its branch, commits there and reports to the coordinator. The coordinator reviews, merges into `main` and pushes `main` to `origin` (private, never force-pushed). Implementers do not push.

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

## T3b Chat UI per tab (step 3)

Goal: each tab's chat panel works end to end on top of T3a. A person opens a Markdown or code file, picks an agent, asks for a change, sees the edit land in the editor and saved, and can undo it from the chat or from the history popover.

Where: `crates/margin` (the app). Change `crates/margin-agent` only where the app needs a small hook, and keep its tests green.

What exists:

- T2's app: `ChatPanel` entity per tab with a placeholder, the `editors::TextDocument` seam (`text`, `selection`, `replace_range` on `Entity<TextEditor>`), `MarginWindow::active_text_editor` and `text_editor_for_path` for background tabs, the first-launch screen without its agent card.
- T3a's library: `AgentPool`, `registry`, `FileChat` with turns, the write guard, auto-save, history and undo, `chat_store` for transcripts and session ids, `policy`, the per-file MCP server reached through a stdio shim (`ShimCommand`), and the `TextBuffer` trait the app must implement for the open document.

Scope:

1. Bridge the async core to GPUI. margin-agent runs on tokio; run one tokio runtime on a background thread and pass events into GPUI entities. Implement T3a's `TextBuffer` for the open editor through T2's `TextDocument`, so agent edits go into the live editor (with the person's caret kept, as T2 already does) and not straight to disk.
2. The MCP shim. The `margin` binary gets a hidden `mcp-shim` mode (or ships the shim next to it) and passes it as the `ShimCommand`, so the app needs no other binary at run time.
3. Chat panel per tab, per `DESIGN.md` and screens 01, 02, 06 and 09: no header; the person's messages; the agent's streamed text with Markdown rendering; collapsed thoughts; tool-call rows with status; the Edited card (what changed, where it was saved, History and Undo); errors from the agent in plain words; Stop while a turn runs.
4. Composer: multi-line input, Return sends and Shift+Return makes a new line, context chips, and the agent and model dropdown in the composer footer showing only the agent icon and the model name.
5. Agent picker popover (screen 03): installed agents from the registry with their models, "Add an ACP agent" opening the agents config file, and "Make this the default for files I open next". Changing the agent of a tab shows that agent's own chat for the file, with its own session and model. The default agent persists.
6. Context: the person's current selection in the Markdown or code editor shows as a chip (`Lines 14–18`) and goes with the prompt. While a turn runs and after it, the range the chat refers to gets the 2 px `context` outline with the "In chat" label, if gpui-component's editor allows drawing it; if not, report the gap and show only the chip.
7. History popover from a clock icon in the title bar and ⌘Y (screen 06): every step by the person or the agent for the active tab, with Undo per agent step and Restore for the version the file had when opened. Undo refusals from T3a (later changes would be lost) show as a short message, not a silent failure.
8. Undo. The Edited card's Undo and ⌘Z right after an agent turn (while the editor has had no edit since) revert that turn through T3a. Otherwise ⌘Z stays the editor's own undo.
9. Permission requests the policy does not settle show inline in the chat with Allow and Deny. Writes to the open file outside the editor tools stay denied as T3a does.
10. First launch: add the agent card from screen 05 (default agent selection) and restore the lead line "then choose the agent for its chat".
11. Restore: reopening a file shows its saved transcript and resumes the session when the agent supports it.

Acceptance scenarios:

- Given a Markdown file is open and the fake agent is selected, when the person asks for a change, then the agent's text streams into that tab's chat, the edit appears in the editor without moving the person's caret, the file is saved after the turn, and an Edited card appears.
- Given that card, when the person clicks Undo, then the editor and the file return to the bytes before the turn, and the history popover lists both steps.
- Given two tabs, when the person sends a prompt in one, then the other tab's chat is unchanged, and switching tabs mid-turn keeps the turn running and shows it on return.
- Given lines are selected in the editor, then the composer shows a `Lines a–b` chip and the prompt carries that range.
- Given the picker, when the person chooses another agent and ticks the default box, then the tab's next turn uses it and a newly opened file starts with it.
- Given Claude Code's ACP adapter, when the person asks it to edit a Markdown file in the app, then the edit lands, is saved, and can be undone. Record the screen states as offscreen captures.
- Given Margin is quit and reopened, then each restored tab shows its chat transcript.
- Given ⌘Y, then the history popover opens for the active tab, matching screen 06's popover.

Evidence: offscreen captures (T2's `capture` feature) in light and dark of the chat mid-turn, the Edited card, the picker, the history popover and first launch with the agent card.

---

## T4 Board editor: FigCraft boards in a tab (step 4)

Goal: whiteboard files open in a Margin tab, drawn and edited by FigCraft's board mode running as an extension process, with the file's chat able to read and change the board. This is the first extension editor, so it also turns the T1 spike into the real editor protocol on both sides.

Why FigCraft: storytold's FigCraft already has a board file kind (sticky notes, sections, shapes with text, connectors, mind maps, code blocks, stamps, templates, Mermaid to board) and opens FigJam `.jam` files. Margin hosts it; it does not write a whiteboard from scratch. In the UI, call the editor "Boards" or "FigCraft", not FigJam.

What exists:

- T1 (`spikes/surface`): Mach rendezvous, IOSurface pairs, `frame` and `frameDone`, input and IME forwarding, suspend, restart, the vendored BGRA patch. Read `spikes/surface/README.md` and `~/.local/state/margin/tasks/spike-surface/REPORT.md`.
- T2 and T3b (`crates/margin`): tabs, the editor registry, the chat per tab, history and undo, the "In chat" context. T3a (`crates/margin-agent`): `EditorTools`, the tool filter, byte-snapshot history, auto-save after a turn.
- The earlier web-based FigCraft extension implemented the editor contract in `app/src/editor.rs` and FigCraft's MCP tools in `mcp.rs`, against a pinned FigCraft rev. Reuse them; replace only the web start-up (`web.rs`).

Layout and build:

1. `crates/margin-editor-protocol`: message types and the transport (length-prefixed JSON on fd 3, `bytesLen` payloads, the Mach rendezvous), with no GPUI and no egui. Both sides use it. Move the reusable parts of `spikes/surface` here rather than copying them.
2. `editors/margin-editor`: the child-side library. Offscreen egui on wgpu into the host's IOSurfaces, input and IME into egui, the `Editor` trait (open from bytes, save to bytes, dirty, reload, selection, MCP), and MCP over the socket. It is outside the root workspace, because each extension pins its own egui.
3. `extensions/figcraft/`: its own Cargo workspace and `Cargo.lock`, excluded from the root workspace, with FigCraft as git dependencies at one pinned rev (start from Band's rev or the v0.21.0 release, whichever has the board features below) and storytold's egui fork as FigCraft requires. Binary `figcraft-margin`, plus `margin-extension.json` and a generated `tools.json` as in `PROTOCOL.md`. Selectors: `*.figcraft` and `*.jam`.
4. Host side in `crates/margin`: an extension editor kind in the editor registry. It spawns the executable from a development extensions folder (`MARGIN_EXTENSIONS_DIR`, no install or catalog yet), runs one process per extension serving every tab of its type through `doc` ids, shows frames with `surface()`, forwards input and IME, handles `dirty`, `save`, `saveFailed`, `reload` and `selection`, and shows the stopped state with Restart if the process dies (reopen the tab from disk).
5. Agent tools: an `EditorTools` implementation that proxies the extension's MCP tools over the socket, filtered by T3a's rules (hide `agent: false`, open, save, export, window-driving tools; fill `doc`). Board commands reach the agent through `list_commands` and `run_command`; keep `mermaid_to_board` if the pinned rev has it.
6. History: byte snapshots through `save` and `reload`, as T3a does for text. Undo of an agent turn sends `reload` with the snapshot bytes. Auto-save after each agent turn sends `requestSave`.
7. Context: the editor's `selection` (`address`, `label`, `rect`) becomes the composer chip (for example `Sticky · Went well`) and Margin draws the `context` outline and "In chat" label over the surface at `rect`.
8. `.jam` files. FigCraft opens them but cannot write `.jam`. Opening a `.jam` shows the board; the first save, including the auto-save after an agent turn, writes `<name>.figcraft` next to it and the tab moves to that file, with a one-line notice in the chat. The `.jam` file is never written.

Acceptance scenarios:

- Given `retro.figcraft`, a board made from FigCraft's retrospective template, when it is opened, then the board shows in the tab with the chat panel beside it, and the first frame shows within 300 ms of a warm start.
- Given the board, when the person drags a sticky and types into one (including Option+e then e), then the board changes, the tab shows the dirty mark, and ⌘S writes a file FigCraft opens again with the change.
- Given the board, when the person asks the agent to add three stickies to "Next steps" and connect them, then the stickies appear live while the turn runs, the file is saved after the turn, the Edited card appears, and Undo returns the file and the shown board to the bytes before the turn.
- Given a sticky is selected, then the composer shows its chip, the prompt carries it, and the `context` outline sits on the sticky.
- Given two board tabs, then one `figcraft-margin` process serves both, and each tab's chat and tools reach only its own board.
- Given a `.jam` file, when it is opened and the agent edits it, then `<name>.figcraft` is written next to it, the tab moves to it, and the `.jam` bytes are unchanged.
- Given the process is killed, then the tab shows the stopped state, and Restart reopens the board from disk.
- Given nothing changes for 10 s, then the board process uses 0% CPU. Record its footprint with one and with two boards open.

Evidence: real window captures where possible (the screen is unlocked now; `screencapture -l <window id>` works from the coordinator's terminal, ask if yours is denied), otherwise offscreen captures of the host plus PNG dumps of the shown IOSurface, in light and dark.

---

## T5 Board tab shows one file, with no FigCraft chrome (step 4)

Goal: a board tab is an editor for that one file and nothing else. Today `figcraft-margin` shows the whole FigCraft app inside the tab: its own file tabs, the home button and "+", the left rail (File, Assets, Icons, Agent, Variables) with its panels, and FigCraft's built-in AI agent. The person can open more files inside the tab (Aleksandar ended up with "Landing page" and two "Untitled" tabs inside one Margin tab). Margin already provides tabs, files and the agent, so all of that goes.

What the tab shows: the board canvas and FigCraft's bottom board toolbar (select, sticky, shapes, connector, text, section, stamps and the rest). Nothing else, except FigCraft's floating editing controls that belong to the canvas (the colour and size bar over a selected sticky, selection handles, the "+" handles to add connected stickies). The right properties panel stays hidden; if FigCraft opens it on selection, turn that off too.

Where: `extensions/figcraft/` and, only if needed, a patch of FigCraft itself.

Scope:

1. Use what FigCraft already has first. Read `crates/ui-egui/src/app.rs` at the pinned rev (the cargo checkout is in `~/.cargo/git/checkouts/figcraft-*`): `view.ui_minimized` (Minimize UI) removes the rail and both sidebars and keeps the toolbar; `view.ui_hidden` (Hide UI) takes the toolbar too, so do not use it; the tab strip is drawn by `tabs::tab_bar` unless the window is view-only.
2. Where no switch exists (the tab strip while still editing, the right panel on selection, the Agent panel, Share and presence), add the smallest change to FigCraft: an "embedded editor" option on `FigApp` that skips those parts. Carry it as a patch: vendor only the crates you change under `extensions/figcraft/vendor/` with `[patch]` in the extension workspace, and write the diff to `extensions/figcraft/vendor/PATCHES.md` so it can go upstream to storytold later. Do not fork or push anything to GitHub.
3. One document per `FigApp`, for good. Block every way FigCraft creates, opens, switches or closes files or tabs inside the editor: menu commands, shortcuts (⌘N, ⌘T, ⌘O, ⌘W, ⌘1 to ⌘9, Ctrl+Tab), the home screen, templates, drops of other files, and the `file.*` and `tab.*` commands from input. Margin's own shortcuts for those keep working, because Margin handles them before forwarding input.
4. FigCraft's built-in AI agent is off: no Agent panel, no agent shortcut, no agent settings, and no network calls from it. The agent tools from T4 that Margin's chat uses stay as they are.
5. Keep the board's own collaboration features that work offline (timer, voting) only if they need no panel; otherwise leave them out and say which.
6. The start state of a board tab: the whole board fitted in view, nothing selected.

7. Margin's shortcuts win in board tabs. Keys bound to Margin actions (⌘S, ⇧⌘S, ⌘N, ⌘O, ⌘W, ⌘Q, ⌘Y, ⌘1 to ⌘9) and the File menu are handled by Margin and never forwarded to the extension. Aleksandar could not save or create a file while a board tab had focus; reproduce that first and record what happened.
8. New file button. A "+" button sits right after the last tab in the title bar. It opens a menu of every file type Margin can create, each with its icon and extension:
   - Built in: Markdown (`.md`), Plain text (`.txt`), and a "Code file" submenu with the languages the code editor highlights (Rust, TOML, JSON, JavaScript, TypeScript, Python, Shell).
   - From extensions: each extension declares what it creates in `margin-extension.json` (a `create` list with a label, an extension and how to make an empty file: a template file shipped with the extension, or an empty `init` the editor fills in). FigCraft declares Board (`.figcraft`).
   The "+" shows only when at least one tab is open. With no tabs, the first-launch screen's New file entry does the same job, and the title bar shows only the window controls and the title.
   Choosing a type shows the macOS Save panel (name and folder, with "Untitled" and the extension filled in), creates the file on disk, and opens it in a new tab with its own chat. A tab is always a file on disk, so auto-save and history work from the first agent turn. ⌘N opens the same menu. Document the `create` field in `PROTOCOL.md`.

9. FigCraft design files too, not only boards. A `.figcraft` file of the design kind, and a Figma `.fig` file, open in the same extension. A design tab keeps what design work needs: the canvas, the toolbar, the Layers panel on the left and the Design panel on the right (with FigCraft's own Prototype and Inspect tabs inside it). It drops the same app chrome as boards: FigCraft's file tabs, home, "+", the rail entries that open other files or libraries outside this file, FigCraft's AI agent, Share and avatars. `.fig` works like `.jam`: FigCraft opens it, and the first save writes `<name>.figcraft` next to it. The "+" menu offers both Board and Design file.

10. No breadcrumb bar. Remove the bar above the editor (folder › file name, and the language or editor name on its right) from every editor: Markdown, code, plain text, the no-editor placeholder, the install card and extension editors. The editor starts right under the title bar. The tab's tooltip shows the full path instead.

11. Nothing drawn over editors, no file chip. Remove the "In chat" outline and label that Margin draws on the editor for the chat's context, in every editor (the Markdown and code decoration from T3b and the overlay at `viewRect` from T4). The person's selection shows only as the chip in the composer. Remove the file chip from the composer: the chat always refers to the file in its tab. Prompts still carry the file and the selection to the agent as before. `DESIGN.md` is updated to match.

Acceptance scenarios:

- Given `retro.figcraft` opens in Margin, then the tab shows only the canvas and the bottom board toolbar: no FigCraft tabs, home button, "+", left rail, panels, Share or avatars. Capture it in light and dark.
- Given the board, when the person selects a sticky, then the canvas controls for it appear (colour bar, handles) and no side panel opens.
- Given the board has focus, when the person presses ⌘N, ⌘T, ⌘O or ⌘1, then FigCraft opens or switches nothing, and Margin's own action for that key happens (for example ⌘N opens a new Markdown tab in Margin).
- Given a file is dropped onto the board, then it opens as a Margin tab (or is refused), never as a FigCraft tab.
- Given the board, then there is no way to reach FigCraft's own AI agent, and Margin's chat can still add and connect stickies as in T4.
- Given a board tab has focus, when the person presses ⌘S, then Margin saves the board (the dirty mark clears and the file on disk changes) and FigCraft opens no dialog or tab. The same keys still work in Markdown and code tabs and from the File menu.
- Given the "+" button after the last tab, when the person clicks it or presses ⌘N, then a menu lists Markdown, Plain text, the code languages and Board, each with its icon. Choosing Board and a name in the Save panel creates `<name>.figcraft` on disk, which opens as an empty board in a new tab, and FigCraft opens it again.
- Given no tab is open (the first-launch screen), then the title bar has no "+"; after the first file opens, the "+" appears after its tab, and closing the last tab hides it again.
- Given the Save panel is cancelled, then no file and no tab are created.
- Given any tab (Markdown, code, board, design, placeholder), then no breadcrumb bar shows above the editor, and hovering the tab shows the file's full path.
- Given a selection in any editor, then the composer shows only the selection chip (no file chip), nothing is drawn over the editor, and the prompt still carries the file and the selection.
- Given a design-kind `.figcraft` (for example FigCraft's mobile-app template), when it opens, then the tab shows the canvas, toolbar, Layers and Design panels, and none of FigCraft's tabs, home, AI agent, Share or avatars; the agent can change a layer through Margin's chat, and undo works.
- Given a `.fig` file, then it opens as a design, and the first save writes `<name>.figcraft` next to it and leaves the `.fig` unchanged.
- Given everything T4 covered (drag, type, save, the agent turn, undo, the selection chip, two board tabs, `.jam`, restart), then it still passes. Rerun T4's `board-scenarios.sh`.

---

## T6, T7, T8: WordCraft, GridCraft and DeckCraft in a tab (step 4)

Goal: Word documents, spreadsheets and presentations open in Margin tabs the way boards do after T5. Each tab is an editor for that one file: the ArtCraft app's own ribbon, panels and canvas, and none of its app chrome. The file's chat edits it through the app's MCP tools, every agent turn is saved and can be undone, and the person's selection goes to the chat as a chip.

One task per editor, each in its own worktree and agent:

| Task | Extension | Opens | "+" menu entry | Selection chip | Band glue to port |
|---|---|---|---|---|---|
| T6 | WordCraft | `.docx`, `.odt`, `.rtf` | Document (`.docx`) | `Paragraph 4`, or a heading's text | `band-extensions/extensions/wordcraft/app` (945 lines) |
| T7 | GridCraft | `.xlsx`, `.csv` | Spreadsheet (`.xlsx`) | `Budget!F5:F14` | `band-extensions/extensions/gridcraft/app` (1,380 lines) |
| T8 | DeckCraft | `.pptx` | Presentation (`.pptx`) | `Slide 2 · Title` | `band-extensions/extensions/deckcraft/app` (867 lines) |

What exists: T4's `margin-editor-protocol`, `editors/margin-editor` and the host side in `crates/margin`; `extensions/figcraft` as the worked example (README, manifest, `tools.json`, single-document handling, tool restrictions); T5's work on chrome, Margin's shortcuts and the `create` manifest field, which is in progress on `ext/boards-chrome`.

Scope, for each editor:

1. `extensions/<name>/`: its own Cargo workspace and lock, excluded from the root workspace, with the app as git dependencies at its latest release (WordCraft 0.21.0, GridCraft 0.20.0, DeckCraft 0.20.0, or newer) and the egui it requires. Binary `<name>-margin`, `margin-extension.json` with selectors and a `create` entry, and a generated `tools.json` where every tool sets `readOnlyHint`.
2. Port Band's `editor.rs` and `mcp.rs` to the margin-editor `Editor` trait; drop `web.rs`.
3. One document per editor instance, for good: block every way the app creates, opens, switches or closes documents (menus, shortcuts, start screen, templates, drops, its commands from input). Margin's shortcuts are handled by Margin.
4. No app chrome: the app's own document tabs, home or start screen, File or Backstage menu, title bar, and any built-in AI agent or AI panel. Keep the ribbon, the formula bar (GridCraft), the slide thumbnails (DeckCraft), panels and the status bar inside the document if the app has one for the document (zoom, page count). Prefer the app's own switches; where none exists, carry the smallest patch under `extensions/<name>/vendor/` with `[patch]` and record the diff in `vendor/PATCHES.md`. Do not fork or push anything.
5. Agent tools: hide `agent: false`, open, save, export, new-document, document-list and window-driving tools (click, key, pointer, UI inspection, window screenshots); refuse `execute`, `run_command` and `batch` steps that open, save, export or create files, as T4 does for FigCraft. Keep the rest (for WordCraft roughly `get_text`, `inspect_document`, `render_page`, `select_text`, `type_text`, `list_commands`, `execute`, `batch`, `undo`; for GridCraft `inspect_workbook`, `read_range`, `get_cell`, `evaluate_formula`, `list_functions`, `write_range`, `set_cell`, `format_range`, `insert_chart`, `create_table`, `sort_range`, `filter`, `list_commands`, `execute_command`; for DeckCraft `inspect_document`, `inspect_slide`, `render_slide`, `go_to_slide`, `add_slide`, `add_shape`, `add_text_box`, `set_text`, `insert_picture`, `insert_table`, `insert_chart`, `select`, `type_text`, `list_commands`, `run_command`, `batch`).
6. Formats the app opens but cannot write go to a sibling file on first save, as `.jam` does (for example `.rtf` or `.odt` to `.docx` if WordCraft can't write them; `.csv` stays `.csv` if GridCraft writes it).
7. Selection: report it with `address`, `label` and `viewRect`, so the chip and the "In chat" outline work.

8. T8 only: presentation mode. Starting a slideshow in DeckCraft (its ribbon's "From beginning" and "From current slide", F5 and ⇧F5, or ⌘↩) plays the slides full screen. DeckCraft has no window of its own inside Margin, so this needs a small generic host capability, `present`: the editor sends `present {on: true}` (and `false` when the show ends), and Margin puts the window into macOS full screen with only that tab's surface filling the display (no tabs, title bar, chat or cursor while idle), forwards input as usual, and restores the window exactly on exit. Esc, the end of the show, and DeckCraft's own "End show" leave it; Margin's own exit (Esc twice, or the window leaving full screen) tells the editor with `present {on: false}`. Slides advance with click, Space, arrows, Page Up and Down and the presenter remote's keys; transitions and animations play; slides render at the display's full resolution and scale. Presenter view on a second display is out of scope; if DeckCraft has one, it may show the presenter view in the tab while the slides play full screen only if that needs no second window, otherwise leave it out and say so. Document `present` in `PROTOCOL.md` so FigCraft's prototype mode can use it later. Keep the host change small and in its own commit; T5 is also changing `crates/margin/src/extensions/view.rs`.

Acceptance scenarios, for each editor (use small real files: `/tmp/memtest/{doc.docx,sheet.xlsx,deck.pptx}`, Band's fixtures, or the app's samples):

- Given a file of the type, when it opens, then the tab shows the document with the app's ribbon and panels and none of its app chrome or AI agent, in light and dark; first frame within 300 ms of a warm start.
- Given the person edits it (typing, including Option+e then e), then the dirty mark shows and ⌘S writes a file the app and the standalone app open again with the change.
- Given the person asks the real Claude Code agent for a change (T6: rewrite a paragraph and make a heading; T7: total a column and format it as currency; T8: add a slide with a title and three bullets), then the change shows live, the file is saved after the turn, the Edited card appears, and Undo returns the file and the shown document to the bytes before.
- Given a selection, then the composer shows its chip, the prompt carries it, and the outline sits on it.
- Given ⌘N, ⌘O, ⌘T or ⌘W with the tab focused, then the app opens or switches nothing and Margin's own action runs.
- Given two files of the type, then one process serves both, and each chat reaches only its own file.
- Given the process is killed, then the tab shows the stopped state and Restart reopens the file.
- Given the "+" menu (after T5 is merged), then the entry creates an empty file of the type through the Save panel and opens it.
- Given nothing changes for 10 s, then the process uses 0% CPU; record its footprint with one and with two files.
- T8 only: given a deck with three slides, one transition and one animation, when the person starts the slideshow from the beginning, then the slides fill the screen at full resolution, Space and the arrows move through slides and the animation, the transition plays, and Esc returns to the same tab, window size and position, with the chat as it was. Starting from the current slide starts there. The agent cannot start a slideshow (the start commands are refused for the agent). Record frame times during a transition.

---

## T9 App bundle, icon and extensions installed on demand (step 5)

Goal: Margin is a real Mac app that Aleksandar can open from Finder, with its own icon. A fresh Margin has no extensions. When a file needs one, Margin offers to install it and then shows the file.

What exists: the extension host and manifests (T4, T5), the `create` field (T5), and the extensions in `extensions/figcraft`, `extensions/wordcraft`, `extensions/gridcraft` and `extensions/deckcraft` (T4 to T8). Today Margin loads extensions from `MARGIN_EXTENSIONS_DIR` only.

Scope:

1. App bundle. A script (`scripts/bundle.sh`) builds `dist/Margin.app`: the `margin` binary, `Info.plist` with bundle id `dev.margin.Margin`, version, the icon, and document types for every built-in format and every format an extension in the catalog opens, so Finder's Open With and double-click work. Launching from Finder must find agents: read the person's login-shell `PATH` once at start (the way Zed does), since the Finder `PATH` is short. Ad-hoc signing is enough for now.
2. Icon. Design an original icon in Margin's visual language (`designs/DESIGN.md`): a macOS-style rounded square, a page with a margin rule, and the `context` purple as its only accent. Source as SVG in `designs/icon/`, rendered to the full `.iconset` sizes and packed with `iconutil` into `Margin.icns`. Show it as a PNG in the report.
3. Catalog. A catalog file in the format `PROTOCOL.md` describes (one `index.json` listing each extension: id, name, version, description, the selectors it opens, its `create` entries, and per platform the archive URL and sha256). For now the catalog and archives are local, built by `scripts/package-extensions.sh` into `dist/catalog/` (one `.tar.gz` per extension with the manifest, `tools.json` and the executable for this Mac's architecture). Margin reads the catalog from a URL in its settings, defaulting to the local `dist/catalog/index.json` as a `file://` URL, so moving it to a web server later changes only the URL. No network fetches beyond that URL.
4. Installed extensions live in `~/Library/Application Support/Margin/extensions/<id>/<version>/`. Margin loads installed extensions at start. `MARGIN_EXTENSIONS_DIR` still works for development and wins over installed ones.
5. First start has no extensions. Opening a file whose type no installed editor handles, but the catalog does: the tab shows an install card in place of the editor (the extension's name, what it opens, its size, and Install), and nothing is spawned yet. Install downloads the archive, checks its sha256, unpacks into a temporary folder, moves it into place, then the tab opens the file with it. Failures (checksum, unpack, missing executable) show in the card with Retry. A file type nobody handles keeps the existing placeholder.
6. The "+" menu lists built-in types and installed extensions' `create` entries, and then, under "More", the catalog's `create` entries for extensions not installed yet; choosing one installs it first.
7. Opening from Finder. Dropping files from Finder onto the title bar, tabs or editor opens each as a tab (files dropped on the chat attach to the message, per T10 item 9), or focuses its tab; a file type that needs an extension shows the install card. Finder's Open With > Margin and double-click (for types Margin is the default for) open the file in the running Margin, or start Margin with it. Margin handles the macOS open-documents event, including several files at once and files opened while Margin starts. T2 wired drops and `on_open_urls` but could not test them; test them now with the bundle.
8. The Extensions dialog (screen 04) is out of scope except for one thing: a way to remove an installed extension, so the first-run path can be tested again. A menu item "Remove extension…" listing installed ones is enough.
9. Standard macOS menu bar. Margin has only "Margin › Quit" and a short File menu now. Give it the menus a Mac app is expected to have, with the standard titles, order and shortcuts, each shown next to its item:
   - Margin: About Margin, Settings… (⌘, , disabled until settings exist), Services, Hide Margin (⌘H), Hide Others (⌥⌘H), Show All, Quit Margin (⌘Q).
   - File: New File… (⌘N, the "+" menu's list as a submenu or the same picker), Open… (⌘O), Open Recent (the session's recent files, plus Clear Menu), Close Tab (⌘W), Save (⌘S), Save As… (⇧⌘S), Revert to Saved.
   - Edit: Undo (⌘Z), Redo (⇧⌘Z), Cut, Copy, Paste, Paste and Match Style where the editor supports it, Delete, Select All (⌘A), Find… (⌘F), Find Next (⌘G), Find Previous (⇧⌘G), and the system's Emoji & Symbols, AutoFill and Start Dictation items, which macOS adds to a menu titled Edit.
   - View: Show or Hide Chat, Show History (⌘Y), Zoom In, Zoom Out and Actual Size where the editor supports them, Enter Full Screen (⌃⌘F).
   - Window: Minimize (⌘M), Zoom, the open tabs with ⌘1 to ⌘9, Show Next Tab (⌃⇥) and Show Previous Tab (⌃⇧⇥), Bring All to Front. Register it as the window menu so macOS manages it.
   - Help: Margin Help (opens the README or the docs page for now). macOS adds the search field.
   Edit items act on whatever has focus: the text and code editors, the chat composer, or an extension editor. For an extension tab, Margin forwards the item as the key event the editor already handles (⌘Z, ⌘C and so on), so FigCraft, WordCraft, GridCraft and DeckCraft get their own undo, copy and paste. Items the focused view can't perform are disabled. Edit › Undo and ⌘Z stay as T3b made them: right after an agent turn, with no edit since, they undo the whole turn (the Edited card's "Undo (⌘Z)"), and the menu item reads "Undo Agent Edit"; otherwise they are the focused editor's own undo, reading "Undo". Redo mirrors this. A key pressed directly and the same menu item must do the same thing, and Margin's `margin_owns` shortcut list stays the single source of which keys Margin keeps.

Acceptance scenarios:

- Given `dist/Margin.app`, then Finder shows the Margin icon for the app, and the app starts from Finder with the first-launch screen.
- Given a fresh Margin (empty Application Support folder), then no extension is installed.
- Given that fresh Margin, when the person opens `budget.xlsx`, then the tab shows the install card for GridCraft; when they click Install, then GridCraft is installed and the spreadsheet shows in the same tab, with its chat. The same holds for `.docx`, `.pptx`, a board `.figcraft` and a design `.figcraft`, each installing its extension once.
- Given a tampered archive (wrong sha256), then the card shows the error and nothing is installed.
- Given the "+" menu on a fresh Margin, then Markdown, Plain text and the code types are listed, and Board, Design file, Document, Spreadsheet and Presentation are under "More"; choosing Spreadsheet installs GridCraft, asks for a name, creates the file and opens it.
- Given a new file, when the person edits it and presses ⌘S, then the file on disk has the change. Check one built-in and one extension type.
- Given Margin started from Finder, then the agent picker finds the agents installed in the person's shell `PATH`.
- Given "Remove extension…", then the chosen extension is gone and its files show the install card again.
- Given files dropped from Finder onto the window (one, and three at once, including one already open), then each opens as a tab or focuses its tab.
- Given Finder's Open With > Margin on a `.md`, a `.xlsx` and a `.figcraft`, with Margin running and with Margin quit, then each opens in a tab, and the `.xlsx` shows the install card on a fresh Margin.

- Given the menu bar, then Margin, File, Edit, View, Window and Help are present in that order, with the standard items and shortcuts listed in item 9.
- Given a selection in a Markdown tab, in the chat composer, and in a board tab, when the person uses Edit › Copy and then Edit › Paste, then each pastes into the same view, and Edit › Undo undoes the last edit in that view.
- Given no tab open, then Save, Close Tab and the Edit items are disabled, and New File… and Open… work.
- Given three tabs, then the Window menu lists them, and choosing one switches to it.

Evidence: a real screen capture of the Finder icon and of the install card if the screen is unlocked, otherwise offscreen renders, plus the icon PNG.

---

## T10 Chat polish: working dots and collapsed tool calls (step 3)

Goal: the chat reads like a conversation, not a log. Aleksandar's references are in `~/.local/state/margin/tasks/chat-polish/` (`ref-17.png` is today's "Working…" label, `ref-18.png` and `ref-19.png` show the collapsed and expanded tool group he wants).

Where: `crates/margin/src/chat` (T3b's chat panel). Leave the composer's chips alone; T5 is removing the file chip there.

Scope:

1. Working indicator. Remove the "Working…" label. While a turn runs and nothing is streaming into the newest message, show three dots that pulse in turn (opacity, `text-3`), where the next text will appear. The animation runs only while a turn runs; an idle chat requests no frames and uses 0% CPU.
2. Collapsed tool calls. Consecutive tool calls within an agent message collapse into one row with a short summary and a chevron: "Searched the web ›", "Read 3 files ›", "Edited the board ›", "Ran 2 commands ›", "Used 4 tools ›" for a mix. The summary comes from the ACP tool kinds (`search`, `read`, `edit`, `execute`, `fetch`, `think`, `other`) and counts. Text the agent writes between tool calls splits groups.
3. Expanded, the group shows a bordered list with one row per call: the kind in `text-3`, then the call's title (the query, the path, the command), cut with an ellipsis, and its own chevron. Expanding a call shows its input and output, collapsed again by default.
4. States: the group row never shows the dots; while a call runs, the working dots show on their own line under the group, as anywhere else in a turn. A failed call shows a `danger` mark on its row and on the group row ("Searched the web · 1 failed ›"). Permission requests stay as their own cards, outside groups.
5. Collapsed is the default, also for transcripts restored from disk. Expanded state is per group and need not survive a restart.
6. The Edited card, thoughts and the person's messages stay as they are.
7. No agent name in the transcript. Remove the agent's name and icon row above its replies ("Claude Code", "Fake agent"). The agent shows only in the composer's dropdown. Each agent has its own chat, so switching agents shows that agent's messages and no line marks the switch.
9. Attachments. The composer gets an attach button (a paperclip, left of the agent dropdown) that opens the macOS Open panel for one or more files, and it accepts files dropped onto the chat and images pasted with ⌘V (screenshots from the clipboard, for example after ⇧⌘⌃4). Each attachment shows as a chip in the composer with its name (or "Screenshot" and a small thumbnail for images) and an ×. On send, images go to the agent as ACP image content blocks when the agent supports images (check `promptCapabilities.image` from `initialize`), other files as resource links (or embedded text resources for small text files), and the message in the transcript shows its attachments. If the agent can't take images, the chip says so before sending. Pasted images are saved under Margin's data folder for that chat so a restored transcript still shows them. A picture in a format the agent does not take (TIFF, BMP) is converted to PNG first. A pasted text over 4000 characters or 60 lines, and a queued message or draft over 64 KB, is kept as a "Pasted text" file ("Pasted SVG" for an SVG) instead of going into the composer. Attachments never change which file the chat belongs to.
8. Composer area (`ref-23.png`). Remove the separator line above the composer and its different background: the area around the composer has the chat panel's own background, so the panel is one surface. No top margin or padding above the composer box; it sits directly under the transcript, keeping only its side and bottom inset. The composer box itself (its border, chips, input, agent dropdown and send button) stays as it is.
10. Send and Stop buttons (`ref-25.png`). The send button shows a paper plane icon (Lucide `send`, or gpui-component's matching icon) instead of the current glyph. While a turn runs, the same spot shows Stop as an icon only, a filled square, with no "Stop" label, in the same size and shape as the send button, with a "Stop" tooltip and an accessible name. ⌘. and Esc still stop the turn.

Acceptance scenarios:

- Given a turn is running and no text has arrived yet, then three pulsing dots show and no "Working…" label; when the turn ends, the dots go and the chat requests no more frames (0% CPU over 10 s).
- Given the fake agent makes three web searches then writes text, then the chat shows one "Searched the web ›" row before the text; clicking it shows three rows with the queries; clicking one shows its input and output.
- Given a mix of a read, an edit and a command, then one "Used 3 tools ›" row shows.
- Given one call in a group fails, then the group row and that call's row show the failure.
- Given the real Claude Code agent searches the web for an answer, then its searches collapse as in `ref-18.png`.
- Given a restored transcript, then its tool groups show collapsed.
- Given a screenshot on the clipboard, when the person presses ⌘V in the composer and sends, then a Screenshot chip with a thumbnail shows, the agent receives an image block (the fake agent echoes it), and the sent message shows the image.
- Given the paperclip, when the person picks two files, then two chips show and the agent receives both as resources; a file dropped on the chat does the same.
- Given an agent without image support, then the image chip warns before sending.
- Given the chat panel, then there is no line and no background change above the composer, and no gap between the transcript's scroll area and the composer box beyond the box's own border, in light and dark.
- Given an idle composer, then the send button is a paper plane; given a running turn, then the button is a square stop icon with no text, and clicking it stops the turn.
- Given any agent reply, then no agent name or icon shows above it; after switching agents, the chat shows that agent's messages and no switch line.

Evidence: offscreen captures in light and dark of the dots, a collapsed group, an expanded group and an expanded call.

---

## T11 Markdown block editor, rendered and editable (step 2)

Goal: a Markdown tab looks like the rendered document, as in Notion, and every part of it can be edited in place. Blocks are added with `/` or by typing Markdown signs such as `### `. A switch shows the plain Markdown source in today's code editor. The file on disk stays plain Markdown.

What exists: Markdown opens in gpui-component's code editor (`crates/margin/src/editors/text.rs`, `TextKind::Markdown`) as highlighted source with soft wrap. The agent edits text files through Margin's text tools with line addresses (`Lines 14–18`), the selection chip reports line ranges, and history, undo, save and auto-save after a turn work on the file's bytes. gpui-component has a read-only Markdown renderer (`TextView::markdown`, used in the chat).

Scope:

1. Mockup first. Before building, draw the rendered mode and the slash menu as HTML in `designs/11-markdown-blocks-light.html` and `-dark.html` with PNGs at 1440×900, following `DESIGN.md` (the `prose` token, 14/21, for body text; headings, lists, quotes and code blocks in Margin's colours, not GitHub's). Send the PNG paths to the coordinator and wait for approval.
2. Rendered mode is the default for `.md` and `.markdown` files. Each Markdown block shows formatted: headings 1 to 6, paragraphs with bold, italic, strikethrough, inline code and links, bulleted, numbered and task lists (nested), block quotes, fenced code blocks with syntax colours (the tree-sitter grammars Margin already has), tables, horizontal rules, and images from relative or absolute local paths. Front matter and raw HTML blocks show as a quiet source block that edits as text.
3. Editing in place. Click anywhere and type. A caret moves across blocks with the arrow keys; Return splits a block (a new list item inside a list, a new paragraph after a heading); Backspace at the start of a block merges it into the one before or turns a list item or heading back into a paragraph; Tab and Shift+Tab nest and unnest list items. Selection can span blocks; Copy gives Markdown, Paste of Markdown gives blocks, Paste of rich text from other apps converts to Markdown. Undo and redo cover every edit. ⌘B, ⌘I, ⌘E (inline code), ⇧⌘X (strikethrough) and ⌘K (link) format the selection.
4. Markdown signs as you type. At the start of a paragraph, `# ` to `###### ` make headings, `- `, `* ` and `+ ` a bulleted list, `1. ` a numbered list, `[ ] ` and `[x] ` a task, `> ` a quote, ```` ``` ```` (optionally with a language) a code block, and `---` a divider. Inline, closing `**bold**`, `*italic*`, `` `code` ``, `~~strike~~` and `[text](url)` turns them into formatting. ⌘Z right after a conversion puts back the typed signs.
5. Slash menu. `/` at the start of a block, or after a space, opens a menu at the caret: Text, Heading 1, Heading 2, Heading 3, Bulleted list, Numbered list, To-do, Quote, Code, Divider, Table, Image. Typing filters it, arrows and Return choose, Esc closes it and leaves the `/`. Image opens the Open panel and inserts a relative path.
6. Block handles. Hovering a block shows a `+` (opens the slash menu for a new block below) and a drag handle in the left gutter; dragging reorders blocks. Task checkboxes toggle on click.
7. Source mode. A switch in the title bar, left of the history clock, toggles Rendered and Source, as two small icon buttons with tooltips; View › Show Markdown Source with ⌥⌘U does the same, and the menu item's check shows the mode. Source mode is today's code editor. The caret and scroll position carry over to the same block. The mode is remembered per file in the session.
8. The file stays the source of truth, byte for byte. Opening and saving a file without edits writes the same bytes. Editing one block rewrites only that block's source; every other byte, including the person's own list markers, emphasis style, spacing and line ends, is kept. The editor never reformats the document.
9. The agent and Margin's features keep working unchanged in rendered mode: the agent's edits through the text tools show live in the rendered view, the selection chip still reports `Lines a–b` of the selected blocks, history, undo, save, auto-save after a turn, find (⌘F) and the Edit menu items all work, and an outside change to the file reloads the view.
10. Performance: a 5,000-line Markdown file opens in under 300 ms to first frame warm, scrolls without dropped frames, and an idle tab uses 0% CPU.

Out of scope: real-time collaboration, comments, databases and other Notion block types beyond item 5, embeds of web content, and a Markdown dialect beyond CommonMark plus GitHub tables, task lists and strikethrough.

Acceptance scenarios:

- Given `edit-contract.md`, when it opens, then it shows rendered in light and dark as the approved mockup, and saving without edits leaves the file's bytes unchanged.
- Given an empty paragraph, when the person types `### Plan`, then it becomes a third-level heading reading "Plan", and the file has `### Plan`.
- Given an empty paragraph, when the person types `/to` and presses Return, then a to-do item is created; clicking its box writes `[x]` in the file.
- Given a bulleted list, when the person presses Return in the last item and then Tab, then a nested item is created, and Backspace on the empty item ends the list.
- Given a paragraph in a file that uses `*` for bullets and `__bold__`, when the person edits a different paragraph and saves, then only that paragraph's lines differ in the file.
- Given the rendered view, when the agent replaces Lines 3–7 through the text tools, then the change shows in the view during the turn, the Edited card appears, and Undo restores the exact bytes.
- Given a selection over two paragraphs, then the chip reads the right `Lines a–b`, and the prompt carries those lines.
- Given ⌥⌘U, then the tab shows the Markdown source with the caret in the same block, and ⌥⌘U again returns to rendered mode; reopening the file keeps the last mode.
- Given a fenced Rust block, then it shows with syntax colours, and typing inside it edits the code as plain text.
- Given a 5,000-line file, then the first frame comes within 300 ms warm, and idle CPU over 10 s is 0.

Evidence: offscreen captures in light and dark of the rendered document, the slash menu, a nested list, a code block and Source mode, byte diffs for the round-trip scenarios, and the agent scenario with the real Claude Code agent.

---

## T12 Settings dialog, and a simpler agent picker (step 5)

Goal: Margin has a Settings dialog for its look and for the chat's agents, and the agent picker in the composer becomes a quick switch because defaults and new agents live in Settings.

What exists: `settings.json` in Margin's data folder holds `default_agent` and `catalog_url` (`crates/margin/src/agents.rs`, `Settings`). The theme follows the system appearance (`theme::apply`, `Appearance::from_window`) with fixed tokens in `crates/margin/src/theme.rs`. Margin › Settings… (⌘,) exists in the menu bar but is disabled (T9). The agent picker (`crates/margin/src/chat/picker.rs`, screen 03 and `ref-41.png`) lists installed ACP agents, a Model column, "Add an ACP agent" and "Make this the default for files I open next".

Scope:

1. Mockup first. Draw the Settings dialog (both sections) and the simplified picker as HTML in `designs/12-settings-light.html` and `-dark.html` with PNGs at 1440×900, following `DESIGN.md` (dialogs have a 12 radius, controls 26 high, sentence-case labels). Send the PNG paths to the coordinator and wait for approval.
2. The dialog. Margin › Settings… (⌘,) opens one dialog over the window, with a sidebar of two sections, Appearance and Chat. Changes apply at once and are saved to `settings.json`; there is no Save button. Esc or the close button closes it.
3. Appearance:
   - Theme: System, Light or Dark. System follows macOS and switches live when macOS does. Every open editor follows, including extension editors (they already get light and dark from Margin).
   - Chat side: Left or Right. The chat margin moves to that side of the editor in every tab; its width and resize handle move with it.
   - Text size: one setting for Margin's reading text, with steps from 12 to 20 pt and a Default button. It scales the chat messages and input (14 pt today), the Markdown and code editors (14 pt prose and 14 pt code today, the same as the chat), and leaves the UI chrome (tabs, menus, buttons) at 13 pt. Extension editors keep their own sizes.
   - Accent colour: the macOS accent colours as swatches (Multicolour/System, blue, purple, pink, red, orange, yellow, green, graphite). System follows the macOS accent colour. The accent drives the focus ring, caret, selection, the send button, the active tab mark, the selection chip and links, in light and dark.
4. Chat:
   - Default agent and model for files opened next: a dropdown of installed agents, and next to it the model dropdown for that agent (the agent's own models, listed once it has started; until then "Agent's default").
   - Agents: the list of ACP agents Margin knows, each with its icon, name, command and whether it is installed. "Add agent…" adds a custom agent with a name, the command and its arguments, and optional environment variables; Margin checks that it starts and answers ACP `initialize` before saving it. Custom agents can be edited and removed; built-in registry agents can be hidden.
5. The simpler picker. The composer's agent dropdown becomes a compact menu: the installed agents (with a check on the current one) and, for the current agent, its models (with a check on the current model). Choosing one switches this file's chat as today. At the bottom, "Agent settings…" opens Settings at the Chat section. The Model column, "Add an ACP agent" and "Make this the default for files I open next" go, since Settings covers them. Keyboard use stays: arrows, Return, Esc.
6. Settings are read at start and when `settings.json` changes on disk, and unknown keys in the file are kept when Margin writes it.

Coordinate with T11 (branch `app/markdown-blocks`), which is building the Markdown block editor at the same time: the text size setting has to reach its rendered view. Put the size in the theme tokens (a `prose` and `mono` size that both editors read) rather than in either editor, and tell the coordinator the token names early so T11 can read them.

Acceptance scenarios:

- Given Settings, when the person picks Dark, then the window and every open tab, including a GridCraft tab, switch to dark at once, and the choice is in `settings.json` after a restart; with System, toggling macOS appearance switches Margin live.
- Given Chat side Left, then the chat margin shows left of the editor in every tab, resizes from its right edge, and stays left after a restart.
- Given Text size 18, then chat messages, the chat input, a Markdown tab and a code tab grow in proportion, and tabs and menus stay at 13 pt.
- Given the purple accent, then the focus ring, caret, send button, active tab mark and selection chip are purple, in light and dark.
- Given default agent Codex with a model chosen, when the person opens a new file, then its chat starts with Codex and that model.
- Given "Add agent…" with a command that is not an ACP agent, then Settings says it did not answer `initialize` and saves nothing; with a working one, it appears in the agents list and in the composer's menu.
- Given the composer's agent menu, then it lists the installed agents and the current agent's models with checks, has "Agent settings…", and has no Model column, add row or default checkbox; choosing another agent switches the chat as before.

Evidence: offscreen captures in light and dark of both Settings sections, the simplified menu, a dark GridCraft tab after the switch, the chat on the left, text size 18, and the purple accent.

---

## T13 Zoom the whole window with ⌘+ and ⌘− (step 5)

Goal: ⌘+ and ⌘− make everything in the window bigger or smaller, as zooming a page in Chrome or the UI in Herdr: tabs, menus drawn by Margin, editors, chat and extension editors, all at once. ⌘0 goes back to 100%.

What exists: Margin's views size themselves with `px()` literals (about 440 of them) and no `rems`, so GPUI's `set_rem_size` would not scale them. View › Zoom In, Zoom Out and Actual Size exist (T9, `crates/margin/src/menus.rs`) and today only forward ⌘=, ⌘− and ⌘0 to an extension editor for its own content zoom. Margin vendors `gpui_platform_apple` (`vendor/gpui_platform_apple`), the macOS window and Metal renderer. Extension editors draw into surfaces sized in device pixels and are told the scale factor through the editor protocol.

Scope:

1. Zoom levels as in Chrome: 50, 67, 75, 80, 90, 100, 110, 125, 150, 175 and 200%. ⌘+ (and ⌘=) steps up, ⌘− steps down, ⌘0 resets. View › Zoom In, Zoom Out and Actual Size do the same, with Actual Size disabled at 100%. The level is one value for the app, saved in `settings.json` and applied at start.
2. Everything scales, without changing each view's code. Recommended way: a zoom factor in the vendored macOS platform layer, so GPUI sees a scale factor of display scale × zoom and a window size in logical pixels divided by zoom, with mouse positions, IME rects and drag-and-drop positions converted the same way. Then every `px()` value, every font and the hit testing scale together, and the drawable stays at the display's real resolution so text stays sharp. If that does not work cleanly, say why and propose the alternative before switching (converting Margin's sizes to `rems` and using `set_rem_size`).
3. Extension editors zoom with the window: their surfaces stay in device pixels and they receive the zoomed scale factor, so egui draws their UI larger or smaller (FigCraft, WordCraft, GridCraft and DeckCraft). Input coordinates sent to them stay correct. Their own content zoom (a sheet's zoom slider, a slide's zoom) stays theirs, reachable from their own controls; ⌘+ and ⌘− now mean window zoom everywhere.
4. A small, quiet zoom indicator: when the level changes, the title bar shows the percentage for about 1.5 s (or in a short toast), as Chrome's zoom bubble does, and nothing at 100% otherwise.
5. Presentation mode (T8) ignores zoom: a slideshow always fills the display at its real resolution.
6. The window keeps its size and position when the zoom changes; only the content scales. The chat margin's width and other saved sizes are kept in logical pixels at 100% and scale with zoom.

T12 is adding a Text size setting at the same time, which scales only reading text through theme tokens. Zoom multiplies on top of it. Do not touch the theme tokens; keep your changes to the platform layer, `menus.rs`, the zoom setting and the extension host's scale factor.

Acceptance scenarios:

- Given a Markdown tab and the chat, when the person presses ⌘+ three times, then tabs, text, the chat and its input all grow to 125%, the window size does not change, and clicks, text selection and drag-and-drop land where the pointer is.
- Given a GridCraft tab at 150%, then its ribbon and grid draw 1.5 times larger and sharp, and clicking a cell selects that cell.
- Given 80% and a restart, then Margin opens at 80%.
- Given ⌘0, then the zoom returns to 100%, and View › Actual Size is disabled.
- Given a deck at 150% and F5, then the slideshow fills the display at its real resolution, and leaving it returns to 150%.
- Given any zoom change, then the percentage shows briefly and goes away, and an idle window uses 0% CPU.

Evidence: offscreen captures at 80%, 100%, 125% and 150% of a Markdown tab with the chat and a GridCraft tab, plus a test that clicks at a known point at 150% and hits the right element.

## T14 Preview images, video and audio when no editor is installed (step 2)

Goal: opening an image, a video or an audio file shows it in the tab, instead of the "no editor" card, when no installed editor handles the file. The chat works as for any other file.

What exists: `MarginWindow::resolve` in `crates/margin/src/workspace.rs` picks an installed editor, then an install card from the catalog, then `EditorKind::Unsupported`, which `TabEditor::Unsupported` draws as a card. GPUI's `img()` draws PNG, JPEG, GIF, WebP, BMP, TIFF and SVG. GPUI's `surface()` element draws a `CVPixelBuffer` on macOS. GPUI has no video or audio playback.

Scope:

1. A new built-in `EditorKind::Preview(MediaKind)` with `Image`, `Video` and `Audio`, chosen by extension and checked against the file's first bytes. Order in `resolve`: an installed editor that claims the file wins; then the preview for a media file; then the install card and the unsupported card as today. When the catalog has an editor for a media file that is not installed, the preview shows a one-line bar above it, "Edit with <name>" and an Install button, which runs the existing install flow.
2. Image preview. Formats: png, jpg, jpeg, gif (animated), webp, bmp, tiff, svg, ico, and heic through macOS ImageIO, converted once to a format GPUI can draw. The image fits the editor area and is never scaled up past 100%. A click toggles between fit and 100%, and at 100% the image scrolls. The background is `bg-editor`, with a checkerboard under transparent pixels. A quiet footer shows the size in pixels and the file size.
3. Video preview: mp4, mov and m4v, through AVFoundation (`AVPlayer` and `AVPlayerItemVideoOutput`), with each frame drawn by GPUI's `surface()` element so popovers and menus draw over it correctly. Do not put a native `AVPlayerView` in the window. Margin draws the controls in its own style: play and pause, a scrubber with the current time and the duration, mute, and space to play or pause when the tab has focus. The video fits the editor area and keeps its aspect ratio. It does not start playing on open.
4. Audio preview: mp3, m4a, aac, wav, aiff, flac and caf, through `AVPlayer`. A centred card with the file name, the duration, play and pause, a scrubber and mute. No waveform.
5. Playback stops when the tab closes and pauses when another tab is activated. A paused or stopped player uses 0% CPU: no timers and no redraws while nothing plays.
6. A file AVFoundation cannot play (for example a webm or mkv) shows the unsupported card with an "Open with default app" button, which uses `cx.open_with_system`.
7. The preview has no selection and no editor tools for the agent. The chat still works, and the agent reads the file with its own tools. History has no steps for a preview. If the file changes on disk, the preview reloads.

Mockup first: draw the image, video and audio previews and the install bar as HTML in `designs/14-media-preview-{light,dark}.html` with PNGs at 1440×900, with the current app around them (title bar, tabs and chat, as T12's mockups do), following `DESIGN.md`. Send the PNG paths to the coordinator and wait for approval before building.

Acceptance scenarios:

- Given a PNG and no image editor installed, when it opens, then it shows fitted in the tab, with its pixel size and file size in the footer, and the chat works.
- Given a 4000×3000 JPEG, when the person clicks it, then it shows at 100% and scrolls, and a second click fits it again.
- Given an animated GIF, then it animates.
- Given an MP4, when it opens, then the first frame shows, paused. When the person presses space, then it plays with sound, the scrubber moves and seeking lands at the dragged time.
- Given a playing video, when another tab is activated, then it pauses, and the idle window uses 0% CPU.
- Given an M4A, then the audio card shows its duration and plays.
- Given a webm, then the unsupported card shows with "Open with default app".
- Given a catalog entry that edits PNGs and is not installed, then the PNG preview shows with the "Edit with" bar, and Install opens the editor in the tab.

Evidence: offscreen captures of each preview in light and dark, a gpui test per media kind that opens a fixture and checks the tab's editor kind, and CPU measured on an idle paused video tab.

## T15 PdfCraft: PDFs in a tab (step 4)

Goal: PDFs open in a Margin tab in PdfCraft, the way T6 to T8 host WordCraft, GridCraft and DeckCraft: the app's ribbon, sidebar and canvas for that one file, none of its app chrome, and the file's chat edits it through PdfCraft's own tools.

What exists: everything T6 to T8 used (`margin-editor-protocol`, `editors/margin-editor`, `extensions/wordcraft` as the closest worked example with its `vendor/PATCHES.md`, the catalog and install flow from T9, `scripts/package-extensions.sh`). PdfCraft is `storytold/pdfcraft`, latest release v0.23.2. Its egui UI is `crates/ui-egui` and its agent tools and MCP server are in `crates/automation` (`tools.rs`, `mcp.rs`). Band has no PdfCraft glue, so the editor and MCP adapter are new rather than ported.

Scope: the same nine points as T6 to T8, with these specifics.

1. `extensions/pdfcraft/`, binary `pdfcraft-margin`, opening `.pdf`. No "+" menu entry: Margin does not create empty PDFs.
2. Keep the ribbon (Home, Annotate, Edit, Page, View), the thumbnails and outline sidebar, find, zoom and page navigation. Remove the document tabs, start screen, file menu, title bar, and PdfCraft's built-in agent, agent settings and any AI panel. Password-protected PDFs ask for the password inside the tab, not in a second window.
3. Agent tools: expose PdfCraft's reading, annotating, form-filling, page organising and text-editing tools from `crates/automation`, each with `readOnlyHint` set. Hide open, save, export, print, new-document and window-driving tools, and refuse batch or command steps that do any of those, as T4 to T8 do.
4. Saving: ⌘S writes the PDF in place. Annotations, filled forms, page moves, rotations and text edits survive a reopen in PdfCraft and in Preview.
5. Selection chip: a text selection reports `Page 3 · "first words…"`, a selected annotation `Page 3 · Highlight`, a page in the sidebar `Page 3`.
6. Add it to the catalog in `dist/catalog` through `scripts/package-extensions.sh`, so opening a PDF without it installed offers the install card.

Acceptance scenarios (use a small text PDF, a scanned one, a form, and a password-protected one, made with the CLI or taken from PdfCraft's test fixtures):

- Given a PDF, when it opens, then the tab shows it with PdfCraft's ribbon and sidebar and none of its app chrome or agent, in light and dark; first frame within 300 ms of a warm start.
- Given the person highlights a sentence and moves page 3 before page 2, then ⌘S writes a file that PdfCraft and Preview show with both changes.
- Given a form, when the person asks the real Claude Code agent to fill it from a short description, then the fields fill live, the file is saved after the turn, the Edited card appears, and Undo returns the file and the view to the bytes before.
- Given a text selection, then the composer shows its chip and the prompt carries it.
- Given ⌘N, ⌘O, ⌘T or ⌘W with the tab focused, then PdfCraft opens or switches nothing and Margin's action runs.
- Given a password-protected PDF, then the password prompt is inside the tab.
- Given the extension is not installed, when a PDF opens, then the install card offers PdfCraft from the catalog, and after Install the PDF shows in the tab.
- Given nothing changes for 10 s, then the process uses 0% CPU; record its footprint with a 5-page and a 300-page PDF.

## T16 HTML editor: rendered page with an inspector, and source (step 2)

Goal: `.html` and `.htm` files open in a built-in editor with two modes, as GenOffice's HTML editor does: a rendered page you can inspect and edit in place, and the source. The agent edits the HTML as text and the page updates live.

What exists: the built-in text editor (`crates/margin/src/editors/text.rs`) with tree-sitter grammars and the Rendered and Source switch in the title bar for Markdown (T11 is building the rendered Markdown mode now). GPUI cannot render HTML, so the rendered mode needs WebKit.

Scope:

1. A built-in HTML editor, chosen for `.html` and `.htm`. Source mode is the code editor with an HTML grammar (add `tree-sitter-html`, with CSS and JavaScript injections if gpui-component supports them). Rendered mode is the default for an existing file; an empty file opens in Source. The title bar's Rendered and Source switch toggles them, as for Markdown.
2. Rendered mode uses the system web view (see Shared technical decisions): create and configure it with `wry` if its macOS web view can be handed to GPUI's native view support, otherwise with `objc2-web-kit`, behind one Margin type that holds all platform code. It is a native child view of the window, laid out over the editor area and kept in place on resize, tab switch, chat resize and T13's zoom (set its page zoom to the window zoom). Margin's popovers, menus and dialogs must still draw on top: while one overlaps the editor area, replace the web view with a snapshot of it and swap back when it closes. If this does not work cleanly, report why and propose another way before building the rest.
3. Loading: the file loads with a `file://` URL and read access to its folder, so relative stylesheets, scripts and images load. Clicking a link to another local `.html` file opens it in a Margin tab, and any other link opens in the default browser; the web view never navigates away from the file. No Margin object or API is exposed to the page except the inspector's message handler.
4. Inspector, in rendered mode: hovering outlines an element; clicking selects it and reports it as the selection, with a chip label such as `section.pricing > h2` and an address that is a unique CSS selector. Double-clicking an element with only text edits its text in place; Return or clicking elsewhere commits, Esc cancels. Delete removes the selected element. Each edit changes only the bytes of that element in the source, found through the parser's source positions, never by serializing the DOM, so the rest of the file stays byte-identical (BOM, line endings, indentation, comments). An edit is one step in history and ⌘Z undoes it.
5. Saving is byte-faithful: an unmodified file is never rewritten.
6. The agent edits the file with the existing text tools. Add one read-only tool, `render_page`, that returns a PNG snapshot of the rendered page at the editor's width, so the agent can see its result. After each agent edit, the rendered page reloads and keeps its scroll position.
7. "+" menu: Web page (`.html`), created with a minimal skeleton (doctype, `lang`, `charset`, `title`, empty `body`).

Mockup first: draw the rendered mode with an element selected and its chip in the composer, the hover outline, an in-place text edit, and Source mode, as HTML in `designs/16-html-{light,dark}.html` with PNGs at 1440×900 and the current app around them, following `DESIGN.md`. Send the PNG paths to the coordinator and wait for approval before building.

Acceptance scenarios:

- Given an HTML file with a relative stylesheet and image, when it opens, then the page renders with its styles and image in the tab, and switching to Source shows the highlighted HTML.
- Given rendered mode, when the person clicks a heading, then the composer shows a chip with its selector, and the prompt carries it.
- Given the person double-clicks a paragraph and changes a word, then only that paragraph's bytes change in the file, the dirty mark shows, ⌘S saves, and ⌘Z restores the word.
- Given the person asks the real Claude Code agent to "make the selected heading red and add a subtitle", then the page updates live, the file is saved after the turn, the Edited card appears, and Undo returns the file and the page to before.
- Given a link to `other.html` in the same folder, when clicked, then it opens in a new Margin tab; an `https` link opens in the default browser.
- Given a menu or the history popover opens over the page, then it draws on top of the page.
- Given the window zoom changes (T13), then the page scales with it and clicks still land on the right element.
- Given a file with CRLF line endings and a BOM, when it opens and is saved unmodified or after an in-place edit, then everything outside the edited element is byte-identical.
- Given nothing changes for 10 s with a static page, then Margin uses 0% CPU.

Evidence: offscreen captures of both modes in light and dark (or real window captures if the web view does not draw offscreen; say which), byte-diff tests for in-place edits, and a gpui test that opens an HTML file and checks the editor kind.

---

## T17 Mermaid diagrams in Markdown (step 2)

Goal: a fenced ` ```mermaid ` block in a Markdown tab shows the diagram, drawn in Margin's colours, and the diagram's code is one click away for editing. The file stays plain Markdown.

What exists: T11's rendered Markdown editor (`crates/margin/src/editors/markdown/`) shows every fenced code block as highlighted code, including `mermaid` blocks. GPUI can draw an SVG as a full-colour image (`img()` with an `Image` of `ImageFormat::Svg`, rendered by resvg). Margin has no web view in the Markdown editor and must not get one for this.

Scope:

1. Pick a pure Rust renderer that outputs SVG. Candidates: `mermaid-rs-renderer` 0.3.1 (MIT, 23 diagram types) and `merman` 0.13.1 (MIT or Apache-2.0, a headless port of Mermaid). Check their `rust-version` against our toolchain, their dependency count and their build size. Render the fixture below with both, plus a flowchart, a sequence diagram and a class diagram. Send the coordinator the SVGs as PNGs, the numbers and your choice, and wait for an answer before building the rest. If neither handles the ER fixture correctly, say so and propose another way.
2. A `mermaid` code block (the info string `mermaid`, any case) shows the rendered diagram instead of the code, centred and scaled down to the editor width (never scaled up past 100%). A small `mermaid` label and a Code button sit at the block's top right, as the language label does today. Code shows the source below the diagram for editing, with the diagram updating as you type, debounced by about 300 ms and rendered off the main thread. The block shows the last good diagram while the source has an error, with the parser's message in a quiet line under it. Clicking outside the block, or Esc, hides the source again.
3. Colours follow the theme: background transparent on the code block's surface, lines and text in Margin's foreground and muted colours, fills from DESIGN.md's surface tokens, in light and dark. Text uses the `prose` font. Switching the theme redraws open diagrams.
4. Rendering is cached per block by source text and theme, so scrolling and typing elsewhere never re-render a diagram. A diagram that takes longer than 2 s to render shows a message instead and does not block the editor.
5. Nothing else changes: the bytes on disk, Source mode, the selection chip with `Lines a–b`, the agent's text tools, history, undo and find all treat the block as the code it is. Selecting the diagram selects the whole block.

6. Expand: an Expand button beside Code (and double-clicking the diagram) opens the diagram in a large dialog over the window, about 90% of the window, with Margin's dialog style. In the dialog the diagram fits the view at first. Zoom with ⌘+ and ⌘− (the dialog's, not the window zoom), pinch, and ⌘ or Ctrl with the scroll wheel, centred on the pointer, from 10% to 800%. Pan by dragging and by scrolling with the trackpad or wheel. A small control bar in a corner has zoom out, the zoom percentage, zoom in, and Fit; ⌘0 fits. Esc or the close button closes the dialog. The diagram stays sharp at every zoom: re-render the SVG at the shown size (debounced) rather than scaling a bitmap. The dialog follows the theme.

Out of scope: Mermaid in the chat, Mermaid in the HTML editor, exporting diagrams, editing a diagram by dragging its shapes, and diagram types the chosen crate does not support (show those as code with a one-line note).

Fixture, an ER diagram from a real document that today shows as code:

```
erDiagram
    sources ||--o{ sync_history : "has runs (cascade)"
    sources |o--o{ documents : "provides (set null)"
    documents ||--o{ chunks : "split into (cascade)"
    embedding_jobs }o..|{ documents : "lists IDs in JSONB (no FK)"

    sources {
        varchar id PK
        varchar name
        varchar type
        boolean enabled
    }
    sync_history {
        serial id PK
        varchar source_id FK
        varchar status
        varchar global_sync_run_id
    }
    documents {
        varchar id PK
        varchar connector_source_id FK "nullable"
        varchar source_type "unique with source_id"
        varchar source_id "external ID, not an FK"
        varchar title
    }
    chunks {
        varchar id PK
        varchar document_id FK
        integer chunk_index
        vector embedding
    }
    embedding_jobs {
        varchar id PK
        jsonb document_ids "document IDs, no FK"
        varchar status
    }
    config {
        varchar key PK
        text value
        varchar type
    }
```

Acceptance scenarios:

- Given a Markdown file with the fixture, when it opens, then the ER diagram shows with its six tables, their columns and the four relationships (the last one dotted), in light and dark.
- Given the diagram, when the person clicks Code and changes `title` to `name`, then the diagram updates within about half a second, and the file's bytes differ only in that word.
- Given the person types an error into the source, then the last good diagram stays with the error message under it, and fixing the error redraws it.
- Given the agent changes the diagram through the text tools, then the diagram updates during the turn and Undo restores the exact bytes.
- Given the fixture, when the person clicks Expand, then the ER diagram opens in a dialog fitted to it; ⌘+ three times zooms in around the pointer with sharp text, dragging pans, Fit returns to the whole diagram, and Esc closes the dialog.
- Given ⌥⌘U, then Source mode shows the fenced block as text.
- Given a file with a flowchart, a sequence diagram and an unsupported diagram type, then the first two render and the third shows as code with a note.
- Given a document with ten diagrams, when it scrolls for 10 s and then sits idle, then no frame drops and idle CPU is 0%.

Evidence: offscreen captures in light and dark of the fixture, the expanded dialog fitted and zoomed to 300%, the Code view with an error, and the three-type file, a byte-diff test for the edit scenario, and a unit test of the cache.

---

## T19 Add and remove rows and columns in Markdown tables (step 2)

Goal: in a rendered Markdown table the person can add and remove rows and columns without switching to Source mode. The file stays a plain GitHub-style pipe table.

What exists: T11's rendered Markdown editor shows tables (`Kind::Table` in `crates/margin/src/editors/markdown/doc.rs`, drawn by `render_table` in `view.rs`) with editable cells, and the slash menu's Table item inserts a new table (`NewBlock::Table` in `edit.rs`). There is no way to change a table's shape in rendered mode. T17 is changing the same editor (Mermaid blocks) at the same time: keep table code in its own functions or module so both merge cleanly, and rebase on main if T17 merges first.

Scope:

1. Hovering a table shows a thin `+` bar along its right edge (adds a column at the end) and along its bottom edge (adds a row at the end), in the accent colour on hover, as Notion does. They take no space when hidden.
2. Right-clicking a cell opens a context menu: Insert row above, Insert row below, Insert column left, Insert column right, Delete row, Delete column, and Align column Left, Center or Right. The header row cannot be deleted; deleting the last body row or the only column is not offered. Use Margin's existing context menu component and style.
3. Keyboard: Tab moves to the next cell and Shift+Tab to the previous one; Tab in the last cell adds a row and moves into its first cell. Return inside a cell moves to the cell below (adding a row at the end), since a pipe table cell cannot hold a line break.
4. A new row or column has empty cells, and the caret goes into its first new cell. A new column's header is empty.
5. Source edits touch only the table's own lines and keep the person's style: leading and trailing pipes if the table has them, the separator row's dashes and colons (a new column gets `---`, or `:--`, `:-:`, `--:` for alignment), and the line ending. Cells in rows the edit does not touch keep their bytes; adding or removing a column changes each row only where the column is. Do not re-pad or realign the table. An escaped pipe (`\|`) is not a cell boundary. A bare pipe inside inline code is one, as GitHub-flavoured Markdown says and the parser does, so edits split cells exactly where the rendered table does.
6. Each change is one undo step, shows live, and marks the file dirty. The agent's text tools, the selection chip and history keep working as for any other block.

Out of scope: dragging rows or columns to reorder them, resizing columns, merged cells, and sorting.

Acceptance scenarios:

- Given a table with leading and trailing pipes, when the person clicks the bottom `+`, then a row of empty cells appears at the end, the caret is in its first cell, and the file gains exactly one line `|  |  |` style row matching the table's pipes.
- Given the person right-clicks a cell in the second column and chooses Insert column right, then a column appears after it, and each table line in the file gains one cell at that position while the other cells keep their bytes.
- Given the person deletes a row, then only that line leaves the file; ⌘Z puts back the exact bytes.
- Given Align column Center, then the separator cell for that column becomes `:-:` style and the column renders centred.
- Given the caret in the last cell, when the person presses Tab, then a new row is added and the caret moves into it.
- Given a cell holding `a \| b` or `` `x\|y` ``, when a column is added elsewhere, then that cell is unchanged.
- Given a table without outer pipes, when a column is added, then the new lines also have no outer pipes.

Evidence: offscreen captures in light and dark of the hover bars and the context menu, byte-diff unit tests for every edit kind (with and without outer pipes, CRLF, escaped pipes), and a gpui test that adds a row through the view.

---

## T20 Start screen with recent files, and a chat that points to agent settings (step 5)

Goal: the window with no tabs shows what the person most likely wants next: their recent files, findable by type and name, plus Open file and New file. Agent choice moves out of the start screen; a chat that has no usable agent says so and opens Settings › Chat.

What exists: the start screen ("Welcome to Margin" in `crates/margin/src/workspace.rs`, around `render_welcome`) has two cards, "Open a file" (Open file, New file, a drop area) and "Default agent" (the detected agents with a radio choice and Other ACP agent). Recent files are kept in `MarginWindow::recent` (`note_recent`, at most 10, saved in the session, shown in File › Open Recent). Settings › Chat chooses the default agent and adds agents (T12). The ⌘N menu (`workspace/new_file.rs`) has the filter-as-you-type pattern to follow.

Scope:

1. Remove the "Default agent" card and the numbered steps from the start screen. Keep the logo, the title and one plain line under it. Remove the footer about switching agents.
2. A row of two actions at the top: Open file (⌘O) and New file (⌘N), as today, with their key hints. New file opens the ⌘N menu.
3. Below them, a Recent files list: one row per file with its type icon (the same badge as its tab), the file name, the folder in muted text with the home folder as `~`, and when it was last opened ("Today 14:20", "Yesterday", "3 Dec"). Click opens it in a tab. Missing files are left out. Keep up to 50 recent files (raise the limit from 10; File › Open Recent still shows the newest 10). Store the last-opened time with each entry, and read old session files that have only paths.
4. Above the list: a search field "Filter by name" (matches the file name and folder, case-insensitive, as you type) and type chips built from the types in the list (for example All, Markdown, Code, Documents, Spreadsheets, Presentations, PDF, Images, HTML), only the ones present. One chip is active at a time; All is the default. ⌘F focuses the field when the start screen shows; arrows move through the list and Return opens the highlighted file. With no matches, one quiet line says so.
5. With no recent files at all, the list area shows the drop area that is there today ("Or drop a file here"). Dropping a file anywhere on the start screen still opens it.
6. Chat without an agent: when a file's chat opens and no agent can be used (none installed, or the chosen one is missing), the chat area shows one short message and a button "Set up a chat agent", which opens Settings › Chat. Once an agent becomes usable (installed, edited or added in Settings), the chat starts with it without reopening the file. With a usable agent, nothing changes.
7. Light and dark, following DESIGN.md, at the window sizes the app supports (from the 720 × 480 minimum).

Out of scope: pinned or favourite files, recent folders, and file previews.

Acceptance scenarios:

- Given 12 recent files of four types, when the window has no tabs, then the start screen shows Open file, New file, the filter field, the chips for those four types plus All, and the 12 files newest first, with no agent section.
- Given the person types `plan` in the filter, then only files whose name or folder contains "plan" remain; choosing the Markdown chip narrows that to Markdown files.
- Given the arrow keys and Return, then the highlighted file opens in a tab.
- Given a recent file was deleted on disk, then it is not listed.
- Given an old session file with recent paths and no times, when Margin starts, then those files are listed without times and nothing fails.
- Given no recent files, then the drop area shows, and dropping a file opens it.
- Given no agent is installed (test with an empty PATH and no agents.json), when a file opens, then its chat shows the set-up message and the button; clicking it opens Settings at Chat.
- Given that chat, when an agent is added in Settings, then the chat starts with that agent.

Evidence: offscreen captures in light and dark of the start screen with recent files, filtered by name, filtered by a chip, empty, and the chat without an agent; gpui tests for filtering, keyboard opening and the no-agent button.

---

## T21 Settings › Extensions: install, update and remove extensions (step 5)

Goal: a third Settings section, Extensions, lists every extension in the catalog and lets the person install, update and remove them, and choose which editor opens a file type when two can.

What exists: Settings (`crates/margin/src/settings_view.rs`) has Appearance and Chat in its sidebar. The catalog (`crates/margin/src/extensions/catalog.rs`: `Catalog::fetch`, `installed`, `install`, `remove`, `human_size`) and `ExtensionHost::install` install an extension on demand when a file needs it (T9, the install card in a tab). There is no way to update an installed extension: an installed version stays even when the catalog has a newer one, so a manifest change in the catalog never reaches an existing install. Follow the Chat section's agent list for the look (rows with a tile, a line of detail, and icon buttons with tooltips: `icon_button`, `crate::assets`).

Scope:

1. Sidebar item Extensions under Chat, with its own icon tile. `Section::Extensions`, and the menu item or command that opens Settings at a section can open it.
2. One row per catalog extension, installed first: the extension's tile (its file-type badge colour and letter, or its icon if the manifest has one), name, version, and one muted line with the file types it opens (`.docx .odt .rtf`) and its size on disk when installed or download size when not. Built-in editors (Markdown, text, HTML, media preview) are listed after a separator as Built in, with their file types and no actions.
3. Actions as icons with tooltips: Install (download icon) for one not installed; Update (with the new version in the tooltip) when the catalog version is higher than the installed one; Remove (trash) for an installed one, which asks first if a tab has a file open in it, and closes those tabs' editors back to the install card. Install and Update show progress in the row (a thin bar or spinner and "Downloading 12 of 58 MB"), can be cancelled, and leave the old version in place if they fail, with the error in the row.
4. An Update all button in the section header when one or more updates exist. Margin checks the catalog when Settings opens and at most once a day in the background; no automatic updates.
5. After an update, tabs with a file open in that extension restart the extension process with the new version at their next idle moment (no unsaved edits lost: wait until the file is saved, or ask).
6. Old versions are deleted after a successful update.
7. When two editors open the same file type (an extension and a built-in, or two extensions), a "Opens with" dropdown per file type in a small table at the bottom of the section chooses the default; saved in settings.json.

Out of scope: third-party catalogs, extension settings pages, and signing.

Acceptance scenarios:

- Given a catalog with five extensions and two installed, when Settings › Extensions opens, then the two installed show first with Remove, the three others show with Install, and built-in editors follow.
- Given an installed extension at 0.21.0 and the catalog at 0.21.1, then the row shows Update with "0.21.1" in its tooltip and the header shows Update all; Update installs 0.21.1, deletes 0.21.0, and a tab open in it restarts on the new version without losing edits.
- Given Install, then the row shows progress and ends as installed; Cancel leaves nothing installed.
- Given an install that fails (catalog unreachable or a bad checksum), then the row shows the error and the previous state stays.
- Given Remove on an extension a tab is using, then Margin asks; confirming removes it and the tab shows its install card.
- Given WordCraft and a future second editor for `.rtf`, then Opens with lets the person pick, and new `.rtf` tabs open in the chosen one.

Evidence: offscreen captures in light and dark of the section with installed, not installed and update rows, a row installing with progress, and the remove prompt; tests for version comparison, update replacing the version folder, and the Opens with setting. Test against a local catalog folder (`CATALOG_DIR` with `scripts/package-extensions.sh --no-build`, or a fixture catalog), never the person's own install.

---

## T22 New files open at once, untitled, and ask where to save on the first save (step 2)

Goal: choosing a type in the ⌘N menu opens a new untitled tab straight away, as TextEdit and Pages do. The Save panel shows only when the person saves it the first time (⌘S, ⌘⇧S, or closing it with changes).

What exists: `choose_new_file_type` in `crates/margin/src/workspace/new_file.rs` shows the Save panel first, then `create_file` writes the type's starting bytes (`NewFileType::initial_bytes`: an extension's template, or text such as the web page skeleton) and opens the file. Only plain Markdown has a true untitled tab (`new_markdown_file`, `Tab::path` is `None`, `untitled_name`), and `save_tab` around `prompt_for_new_path` in `workspace.rs` asks where to save it. Extension editors and the HTML and media editors need a real file: `ExtensionView::new` takes a path. `follow_moved_file` lets a tab and its chat follow a file that moved. Unsaved tabs have recovery copies under `<support>/recovery/tabs` (text, and an extension editor's encoded bytes) and in a dot file in an untitled text tab's draft folder; they are written a second or two after each change, brought up to date at a quit that does not ask, and deleted at a quit that does. `workspace/recovery.rs` holds them.

Scope:

1. Every type in the ⌘N menu opens at once in a tab named `Untitled.<ext>`, `Untitled 2.<ext>` and so on, with the dirty mark, without any panel. An extension that is not installed is installed first, as today.
2. Text types (Markdown, code, HTML) stay in memory as the untitled Markdown tab does now, with `path` `None`, and their editor's usual mode (HTML starts in Source, as an empty HTML file does).
3. Types whose editor needs a file (extensions, and any other editor that reads from disk) get a draft file: the starting bytes are written to `<support>/drafts/<unique folder>/Untitled.<ext>` and the tab opens that file, but shows as untitled and dirty, and is treated as untitled everywhere (tab tooltip and right-click menu have no Finder or Copy Path, File › Save asks where). The draft folder name must not be guessable from outside the app beyond its random part, and nothing in it is shown to the person.
4. First save: ⌘S or ⌘⇧S shows the Save panel at the folder of the active tab's file, or `~/Documents`, with `Untitled.<ext>` as the name. The chosen name gets the type's extension if typed without it (as `create_file` does today). For a draft, Margin first saves the editor's current bytes to the draft, then moves the draft to the chosen place (copy and delete when the move crosses volumes), and the tab, its editor process, its chat and its history follow (`follow_moved_file`). Cancelling the panel keeps the tab untitled and nothing changes.
5. Closing an untitled tab with changes asks Save, Don't Save or Cancel, as macOS does; Don't Save deletes its draft. An untitled tab with no changes since it opened closes without asking and leaves nothing behind. Quitting with untitled tabs asks the same, once for all of them, or keeps them through recovery as today: keep whatever the current quit flow does for unsaved tabs and apply it to drafts.
6. The chat works in an untitled tab: the agent's working directory is the draft's folder (or, for in-memory text, a temporary folder Margin owns), and the agent edits through the editor's tools as usual. After the first save, the chat follows the file to its new place, and the agent's working directory becomes the new folder from its next turn. While the tab is untitled, the agent also has Margin's `save_draft` tool, which takes an absolute path. It moves the draft there and keeps the tab, the chat and the agent's session on the saved file. It refuses an existing file, a file open in another tab and a path with another extension, with a message the agent can read. The tool is not listed for a saved file.
7. Drafts left over from a crash are offered back on the next start (reopened as untitled tabs), and drafts older than 30 days that no tab or session refers to are deleted.
8. File › New (⌘N) stays the menu of types. Opening an existing file is unchanged.

Out of scope: auto-naming files from their first line, iCloud, and versions.

Acceptance scenarios:

- Given ⌘N and Document (WordCraft), then a tab `Untitled.docx` opens at once with the editor ready to type and no panel; typing marks it dirty.
- Given that tab, when the person presses ⌘S and chooses `~/Desktop/notes`, then `~/Desktop/notes.docx` holds the document with the typed text, the tab is named `notes.docx` and is clean, the draft folder is gone, and the chat history moved with it.
- Given ⌘N and Markdown, then an untitled Markdown tab opens; ⌘S saves it as today.
- Given an untitled tab with changes, when the person closes it and chooses Don't Save, then the tab closes and its draft is deleted; with no changes, it closes without a prompt.
- Given an untitled WordCraft tab and the agent asked to "add a title", then the edit lands in the document during the turn, as for a saved file.
- Given Margin is killed with an untitled WordCraft tab open, when it starts again, then the tab comes back untitled with its content.
- Given the Save panel is cancelled, then the tab stays untitled and dirty, and its draft is untouched.

Evidence: offscreen captures of the new untitled tabs for a text type and an extension type, the close prompt, and the saved tab; gpui tests for the draft lifecycle (create, first save moves the file and the chat, Don't Save deletes, clean close leaves nothing), and a unit test for the name with or without the extension.

---

## T18 File panels and file drops for extensions, from the host (step 4)

Goal: when an extension asks for a file panel (PdfCraft's Choose photo, Insert image, stamps; WordCraft, DeckCraft and FigCraft's Insert picture; Export or Save As in any of them), Margin shows the macOS Open or Save panel as a sheet on its own window and hands the chosen paths back. Files dropped on an extension tab reach the extension the same way. This is a generic host capability: no format code goes into the core.

What exists: every adapter starts its app with a files service that cancels every pick (`Services::default()` in `extensions/wordcraft/app/src/editor.rs`, and the same in the other adapters), so these buttons do nothing. The ArtCraft apps ask for panels through the craft host trait `craft::host::Files` (`craft-libs` `crates/host/src/files.rs`: `pick(PickRequest) -> PickId`, answers as `Picked`, with `PickKind` open, open many, folder and save, filters, a title, a directory and a suggested name). The child-side library `editors/margin-editor` and the protocol crate `crates/margin-editor-protocol` carry Margin's messages; `designs/PROTOCOL.md` documents them. Margin forwards mouse and keys to an extension but not file drops.

Scope:

1. Protocol: a child-to-host request `files/pick` with the kind (open, open many, folder, save), title, filters (name and extensions), starting directory and suggested file name, and its answer: the chosen paths, or cancelled. One pick at a time per tab; a second request while one is open is answered cancelled. Add it to `designs/PROTOCOL.md` as capability `files`, declared in the manifest like the others.
2. Host: Margin shows the panel with GPUI's `prompt_for_paths` / `prompt_for_new_path`, starting in the requested directory, else the tab's file's folder. Filters apply where macOS allows. The panel belongs to Margin's window, so it cannot open behind it or steal focus. A tab closed while its panel is open drops the answer.
3. Child library: `margin-editor` gets a `MarginFiles` type that implements `craft::host::Files` over `files/pick`, including reading and writing the chosen files with the access the extension process already has. If the craft trait's version differs between extensions, keep it behind a small adapter per extension rather than forking the trait.
4. Every adapter (FigCraft, WordCraft, GridCraft, DeckCraft, PdfCraft) uses `MarginFiles` instead of the cancelling default. Check each app's pick sites: one-file tools (PdfCraft Choose photo, Insert image, stamps) must work; anything that would open or create another document stays refused, as `designs/PROTOCOL.md` "One file per tab" requires (those picks answer cancelled, quietly).
5. File drops: dropping files on an extension tab sends their paths to the extension as the drop event its UI already understands (egui's dropped files, at the drop position). Margin's own drop handling (opening dropped files as new tabs) applies only outside an extension's area, or when the extension says it does not take drops.
6. Rebuild the five extensions with the new adapter and bump each one's patch version, then repackage the catalog with `scripts/package-extensions.sh`. Do not install them into anyone's Margin home; say in the report which versions the catalog now has.

Out of scope: sandboxing or file access grants beyond what the process has today, and panels for core editors.

Acceptance scenarios:

- Given a PDF in PdfCraft and Fill & Sign › Create signature › Scan, when the person clicks Choose photo, then the Open panel shows as a sheet on Margin's window filtered to images; choosing a photo loads it into the dialog.
- Given WordCraft, when the person inserts a picture, then the panel shows and the chosen image lands in the document.
- Given the panel is cancelled, then nothing changes and the extension keeps working.
- Given PdfCraft's Export as PNG (or any extension's export), then the Save panel shows with the suggested name, and the file is written where chosen.
- Given an extension action that would open another document (an Open file command), then no panel shows and nothing opens.
- Given a photo dragged from Finder onto the Scan dialog, then it loads as if chosen.
- Given a file dragged onto the editor area of a tab whose extension takes no drops, then Margin opens it in a new tab as today.

Evidence: real window captures of the panel as a sheet for PdfCraft and WordCraft (offscreen captures cannot show system panels; use `screencapture -l` with the window id of a Margin you started, and say how), protocol unit tests for the request and answer, a test that a second pick is cancelled, and a fake-extension test in the host for both kinds of panel answered by a test stub.

---

## T23 Windows version (step 6)

Goal: Margin builds and runs on Windows 11 x64 with the same features. The Mac app keeps passing its gates and speed limits.

What was built:

- Per-system modules (`mod.rs`, `macos.rs`, `windows.rs`) for chrome, IPC, shell environment, theme, local time, extension layout, extension process and surfaces, media preview, screenshots and the web view. Shared code has no `cfg` blocks.
- Single instance and the MCP server use a named pipe with an owner-only security descriptor.
- The Windows frame has no system title bar. Margin draws the menu button, tabs and caption buttons. The menu button opens the same menus as the Mac menu bar, built from `menus::app_menus`. Zoom is Ctrl+= and Ctrl+-.
- HTML editing and extensions use WebView2 through `wry`, on `http://<scheme>.<host>/` addresses because WebView2 serves custom schemes that way.
- Media preview uses Media Foundation and WIC. Formats Windows does not decode (for example HEIC and AVIF) do not open.
- Surface extensions share BGRA D3D11 textures with the host through NT handles (`designs/PROTOCOL.md`, "Native transport"). The child draws with wgpu on Direct3D 12.
- Three vendored crates carry Windows-only patches, each with a `PATCHES.md`: `gpui_platform_windows` (window zoom), `gpui` (a shared surface element) and `gpui_renderer_d3d11` (drawing shared surfaces).
- CI runs `windows-core` and `windows-extension` on hosted runners for pull requests. `scripts/windows/` runs the runtime checks on a Windows VM.

Not tried: a real GPU, high-DPI and several monitors, input methods, screen readers.
