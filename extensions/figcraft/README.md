# FigCraft boards

FigCraft's board editor as a Margin extension. Margin starts `figcraft-margin --margin-editor`, one process for every board tab, and shows each board in its tab. The extension opens `*.figcraft` and `*.jam` and writes `*.figcraft`.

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

- `--new-board <template> <out.figcraft>` writes a board from one of FigCraft's board templates, for example `retrospective`.
- `--inspect <file>` opens a file as FigCraft does and prints its nodes as JSON lines: id, type, name, text and bounds.
- `--export-fig <in.figcraft> <out.fig>` writes FigCraft's `.fig` export. A FigJam `.jam` is the same archive with `fig-jam.` instead of `fig-kiwi` at the start of its canvas, which is how FigCraft's own tests make one.

## What the files do

- `app/src/editor.rs` implements `margin_editor::Editor` for one document: one `FigApp` per document, headless (`framework::install_headless`), drawn by `margin-editor`, with the embedded option on. It is ported from Band's `editor.rs`. A board opens fitted in view with nothing selected. Saving always encodes `.figcraft`. `encode` keeps the last encoding while the document is unchanged, so history snapshots of an unchanged board are equal. The selection label names the node and its section, for example `Sticky · Went well`, and carries its bounds in view points.
- `app/src/mcp.rs` answers MCP with FigCraft's own server (`figcraft-mcp`), ported from Band's `mcp.rs`. It refuses `save_file`, `open_file`, `export` with a `path`, a window `screenshot`, and `run_command` or `batch` steps that save, open, close, create or revert files or pass a `path` to a `file.*` command.
- `app/src/services.rs` is FigCraft's platform services: its own File > Save asks Margin to save, and nothing is written anywhere else.
- `app/src/tools_json.rs` prints `tools.json`, FigCraft's `tools/list` with `"agent": false` on `open_file` and `save_file`. Every tool sets `readOnlyHint`.
- `app/src/main.rs` scans the system fonts on a background thread, as FigCraft's desktop app does, so board text lays out with real fonts.

## Known limits

- Clipboard: copy and paste inside FigCraft use egui's events, but nothing reaches the macOS pasteboard yet.
- Save As is not offered for board tabs.
