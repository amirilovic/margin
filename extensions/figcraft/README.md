# FigCraft boards and design files

FigCraft as a Margin extension. Margin starts `figcraft-margin --margin-editor`, one process for every FigCraft tab, and shows each file in its tab. The extension opens `*.figcraft` (boards and design files), FigJam `*.jam` and Figma `*.fig`, and writes `*.figcraft`. Saving a `.jam` or `.fig` writes `<name>.figcraft` next to it.

## What a tab shows

A tab is an editor for one file:

- A board: the canvas and FigCraft's bottom board toolbar, with the canvas's floating controls (the colour and size bar over a selected sticky, handles, the "+" handles), and the timer and voting pill at the top right. Timer and voting stay because both are popovers and need no panel.
- A design file: the canvas, the toolbar, the Layers panel (pages and layers) and the Design panel with its Prototype and Inspect tabs.
- Neither shows FigCraft's file tabs, home screen, "+", rail (Assets and its libraries, Icons, the Agent), Share, avatars or help button.
- A file opens fitted in view with nothing selected.

FigCraft opens, creates, switches or closes no file of its own: `file.new*`, `file.open*`, `file.close`, `doc.switch`, `doc.nextTab`, `window.new` and the rest are refused however they are asked for (shortcuts such as ⌘N, ⌘O, ⌘W and Ctrl+Tab, menus, the Actions palette, drops). A dropped document shows a notice. Margin's own shortcuts never reach FigCraft (see "One file per tab" in `designs/PROTOCOL.md`).

FigCraft's built-in AI agent is off: no Agent panel, no ⌘⇧M, no context menu entries, no settings read, and no provider calls. Margin's chat edits the file through FigCraft's MCP tools, as before.

FigCraft's crates are git dependencies pinned at the v0.21.0 release, rev `8484515ecdaa`. Band's FigCraft extension pins an older rev (FigCraft 0.15) that has no Mermaid to board, so this one uses v0.21.0.

One crate is patched: `vendor/figcraft-ui-egui` adds an embedded editor option, so a board tab shows one file with only the canvas and the board toolbar, and FigCraft's tabs, panels, Share and built-in agent are gone. `vendor/PATCHES.md` describes it and has the diff for upstream.

## Build and run

This folder is its own Cargo workspace with FigCraft's `Cargo.lock`, because FigCraft pins forks of egui through `[patch.crates-io]` and a newer egui than the rest of Margin. Build into the root target folder:

```sh
cd extensions/figcraft
cargo build --target-dir ../../target -p figcraft-margin
mkdir -p bin && ln -sf ../../../target/debug/figcraft-margin bin/figcraft-margin
cargo run --target-dir ../../target -p figcraft-margin --bin tools-json > tools.json
```

Then start Margin with this folder's parent as the extensions folder:

```sh
MARGIN_EXTENSIONS_DIR=$PWD/extensions ./target/debug/margin retro.figcraft
```

`bin/` is not in git. The manifest names `bin/figcraft-margin`.

Gates for this workspace:

```sh
cargo fmt --all --check
cargo clippy --target-dir ../../target --all-targets -- -D warnings
cargo test --target-dir ../../target -p figcraft-margin -p margin-editor
```

`editors/margin-editor` is a path dependency, not a member, so `cargo clippy` compiles it without linting it. Lint it with clippy-driver as the compiler:

```sh
RUSTC_WORKSPACE_WRAPPER= RUSTC_WRAPPER=$(rustup which clippy-driver) \
  CLIPPY_ARGS="-D__CLIPPY_HACKERY__warnings__CLIPPY_HACKERY__" \
  cargo check --target-dir ../../target -p margin-editor --all-targets
```

## Test fixtures

`figcraft-margin` has three helper modes besides `--margin-editor`:

- `--new-board <template> <out.figcraft>` writes a board from one of FigCraft's board templates, for example `retrospective`, or an empty board for `empty`.
- `--new-design <template> <out.figcraft>` writes a design file from one of FigCraft's file templates, for example `mobile-app`, or an empty one for `empty`.
- `--inspect <file>` opens a file as FigCraft does and prints its nodes as JSON lines: id, type, name, text and bounds.
- `--export-fig <in.figcraft> <out.fig>` writes FigCraft's `.fig` export. A FigJam `.jam` is the same archive with `fig-jam.` instead of `fig-kiwi` at the start of its canvas, which is how FigCraft's own tests make one.

## New files

The manifest's `create` list puts Board and Design file in Margin's "+" menu. A new file is a copy of `templates/board.figcraft` or `templates/design.figcraft`, made with:

```sh
figcraft-margin --new-board empty templates/board.figcraft
figcraft-margin --new-design empty templates/design.figcraft
```

## For the next extension editors

WordCraft, GridCraft and DeckCraft reuse three things from this task, all generic in `crates/margin`:

- The `create` manifest field, for their "+" menu entries. Margin builds the menu from every extension's entries.
- Margin's key filter. It needs nothing from the extension: keys bound to Margin actions never arrive.
- One document per app instance. Block every way the app creates, opens, switches or closes documents in the app itself, as `vendor/figcraft-ui-egui/src/embedded.rs` does for FigCraft: one switch on the app, a refusal at the single place its commands run, and the chrome left undrawn. Carry it as a patch of only the crates it touches, with `vendor/PATCHES.md`.

## What the files do

- `app/src/editor.rs` implements `margin_editor::Editor` for one document: one `FigApp` per document, headless (`framework::install_headless`), drawn by `margin-editor`, with the embedded option on. It is ported from Band's `editor.rs`. A board opens fitted in view with nothing selected. Saving always encodes `.figcraft`. `encode` keeps the last encoding while the document is unchanged, so history snapshots of an unchanged board are equal. The selection label names the node and its section, for example `Sticky · Went well`, and carries its bounds in view points.
- `app/src/mcp.rs` answers MCP with FigCraft's own server (`figcraft-mcp`), ported from Band's `mcp.rs`. It refuses `save_file`, `open_file`, `export` with a `path`, a window `screenshot`, and `run_command` or `batch` steps that save, open, close, create or revert files or pass a `path` to a `file.*` command.
- `app/src/services.rs` is FigCraft's platform services: its own File > Save asks Margin to save, and nothing is written anywhere else.
- `app/src/tools_json.rs` prints `tools.json`, FigCraft's `tools/list` with `"agent": false` on `open_file` and `save_file`. Every tool sets `readOnlyHint`.
- `vendor/figcraft-ui-egui` is FigCraft's egui UI with the embedded editor option. `vendor/PATCHES.md` has the change and its diff, and `vendor/gen-patches.sh` regenerates the diff.
- `templates/` holds the files the "+" menu copies.
- `app/src/main.rs` scans the system fonts on a background thread, as FigCraft's desktop app does, so board text lays out with real fonts.

## Known limits

- Clipboard: copy and paste inside FigCraft use egui's events, but nothing reaches the macOS pasteboard yet.
- Save As is not offered for FigCraft tabs.
- A file made from the "+" menu keeps the template's document name ("Board" or "Design file") inside the file, which a design file's Layers panel shows above its pages.
- In a design file, the Layers panel's collapse button does nothing: the panel always shows.
