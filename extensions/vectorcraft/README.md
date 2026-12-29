# VectorCraft drawings

VectorCraft as a Margin extension. Margin starts `vectorcraft-margin --margin-editor`, one process for every VectorCraft tab, and shows each file in its tab. The extension opens `*.svg` and `*.vectorcraft` and writes both. An SVG is written as SVG and a `.vectorcraft` file in VectorCraft's native format.

With the extension installed an `.svg` opens in Margin's Preview (the manifest sets `"preview": true`) and Edit starts VectorCraft. A `.vectorcraft` file has no preview and opens in Edit.

## What a tab shows

A tab is an editor for one file: VectorCraft's toolbar, the canvas, the panels (Properties, Layers, Libraries and the rest), the status bar and the hint bar. It shows no title bar with menus, no document tab strip, no Home screen and no Discord, search or workspace buttons.

VectorCraft opens, creates, switches or closes no file of its own. `file.new*`, `file.open*`, `file.save*`, `file.close`, `document.open`, `window.newWindow`, `window.nextDocument` and the rest are refused however they are asked for: shortcuts such as ⌘N, ⌘O, ⌘W and Ctrl+Tab, the command palette, panels and MCP calls. A file dropped on the tab is not taken by VectorCraft. Margin opens it as its own tab. Margin's own shortcuts never reach VectorCraft (see "One file per tab" in `designs/PROTOCOL.md`).

VectorCraft's agent link is off: no settings are read, no control port opens and no connection file is written. Margin's chat edits the file through VectorCraft's MCP tools. `tools.json` lists them, with `"agent": false` on the tools that open, save, export or list files, take a path, or drive the window with pointer and key input. `src/mcp.rs` refuses those for any caller, and refuses under every other tool any command the embedded mode blocks and any call that names a file on disk.

## Saving

An unchanged drawing saves as the bytes the file has, so opening and saving an SVG does not rewrite it. After an edit, an SVG is written by VectorCraft's SVG writer and a `.vectorcraft` file by its native writer. VectorCraft's SVG writer keeps the first artboard only, as its own File > Save does. `encode`, which feeds Margin's history, is cached by the drawing the session holds, so an unchanged drawing gives equal bytes.

## The selection

The chip in Margin's chat names the selected object by type and name (`Path · moon`) or counts several (`3 objects`). Its address is `{"ids": [..]}`, the parameters of VectorCraft's `select.set`, and the outline is the selection's visual bounds in view points.

## Exports

File > Export, the chat's `export_formats` and `margin export <file> --list` offer three formats, from the manifest's `exports`: `png` (PNG image), `pdf` (PDF) and `svg` (SVG). They go through Margin's shared export, so the menu, the agent and the CLI get the same file and warnings. Every format exports the drawing as it is in memory, so unsaved edits are in it. None of them saves, marks the file dirty or touches the undo stack.

- PNG is the first artboard at 1x, so its pixel size is the artboard's size in points, with a transparent background even when the document setup says white.
- SVG is the first artboard, with its own view box.
- PDF has one page per artboard, written with VectorCraft's default PDF preset.
- With more than one artboard, a PNG or SVG export adds one warning that names the first artboard and says how many others were left out.
- VectorCraft's own notes become warnings, unchanged: a font that is not installed, an image that cannot be decoded, and what a format approximates.
- A drawing that did not open, an unknown format and an encoder error fail the export, and Margin writes no file.

The encoding runs on a worker thread from a snapshot of the drawing (an `Arc<Document>`), so a large drawing does not stall frames. Text still being typed in a text frame is not in the export, as with Save. `app/src/export.rs` has the parameters per format and the warnings, and `app/src/editor_export_tests.rs` has the tests.

## Build and run

This folder is its own Cargo workspace with VectorCraft's `Cargo.lock`, because VectorCraft pins forks of egui and winit through `[patch.crates-io]`. Build into the root target folder:

```sh
cd extensions/vectorcraft
cargo build --target-dir ../../target -p vectorcraft-margin
mkdir -p bin && ln -sf ../../../target/debug/vectorcraft-margin bin/vectorcraft-margin
cargo run --target-dir ../../target -p vectorcraft-margin --bin tools-json > tools.json
```

Then start Margin with this folder's parent as the extensions folder:

```sh
MARGIN_EXTENSIONS_DIR=$PWD/extensions ./target/debug/margin extensions/vectorcraft/fixtures/illustration.svg
```

`bin/` is not in git. The manifest names `bin/vectorcraft-margin`. A cold release build took 7 min 41 s on a 12-core Mac with little other load (22 minutes when the Mac was busy with other builds). The release binary is 438 MB, and 321 MB after the `strip` that `scripts/package-extensions.sh` does. The archive is 123 MB.

Gates for this workspace:

```sh
cargo fmt --all --check
cargo clippy --target-dir ../../target --all-targets -- -D warnings
cargo test --target-dir ../../target -p vectorcraft-margin
```

`editors/margin-editor` is a path dependency, not a member, so `cargo clippy` compiles it without linting it. Lint it as `extensions/figcraft/README.md` describes.

## What the files do

- `app/src/editor.rs`: one embedded `VectorcraftApp` per document, open, save, encode, selection.
- `app/src/export.rs`: the PNG, PDF and SVG exports. `Editor::export_job` in `editor.rs` runs them on a worker thread.
- `app/src/mcp.rs`: VectorCraft's MCP server over the app's control handler, and its refusal list.
- `app/src/files.rs`: VectorCraft's file service over Margin's file panels.
- `app/src/tools_json.rs`: writes `tools.json`.
- `app/src/margin_clipboard.rs`: the Linux clipboard through Margin.
- `vendor/`: the patched `vectorcraft-ui-egui`. `vendor/PATCHES.md` describes it and has the diff.
- `fixtures/`: three SVG files (`icon.svg`, `illustration.svg`, `large.svg`) and `make_fixtures.py`, which writes them.

## Known limits

- Only SVG and `.vectorcraft` are claimed. VectorCraft's other import formats (`.ai`, `.pdf`, `.eps`) are not.
- No Save As or printing. Place picks a file through Margin's panel.
- `script.*` commands are refused, because a script can open files.
- The first launch of a fresh unsigned binary takes seconds while macOS checks it. Later cold starts are 130 to 400 ms to the first frame.
