# GridCraft spreadsheets

GridCraft's spreadsheet editor as a Margin extension. Margin starts `gridcraft-margin --margin-editor`, one process for every spreadsheet tab, and shows each workbook in its tab. The extension opens `*.xlsx` and `*.csv` and writes each in the format it was opened in, so a `.csv` is saved as a `.csv` (see "Known limits" for what that changes). Its "+" menu entry is Spreadsheet (`.xlsx`), made from `templates/empty.xlsx`.

GridCraft's crates are git dependencies pinned at the v0.20.0 release, rev `fc9fd456b700`. One crate, `gridcraft-ui-egui`, is vendored with a small change under `vendor/` (see `vendor/PATCHES.md`). Every other GridCraft crate is the git dependency at that rev.

## Build and run

This folder is its own Cargo workspace with GridCraft's `Cargo.lock`, because GridCraft pins forks of egui through `[patch.crates-io]`. Build into the root target folder:

```sh
cd extensions/gridcraft
cargo build --target-dir ../../target -p gridcraft-margin
mkdir -p bin && ln -sf ../../../target/debug/gridcraft-margin bin/gridcraft-margin
../../target/debug/tools-json > tools.json
```

Then start Margin with a folder that holds this one as the extensions folder:

```sh
MARGIN_EXTENSIONS_DIR=$PWD/extensions ./target/debug/margin budget.xlsx
```

`bin/` is not in git. The manifest names `bin/gridcraft-margin`.

Gates for this workspace:

```sh
cargo fmt --all --check
cargo clippy --target-dir ../../target --all-targets -- -D warnings
cargo test --target-dir ../../target -p gridcraft-margin -p margin-editor
```

`editors/margin-editor` is a path dependency and the vendored crate is a `[patch]`, so `cargo clippy` lints neither. Lint `margin-editor` with clippy-driver as the compiler, as `extensions/figcraft/README.md` shows. The vendored crate keeps GridCraft's own style (`vendor/gridcraft-ui-egui/rustfmt.toml`); its tests run with `cargo test --target-dir ../../target -p gridcraft-ui-egui --lib single_document`.

## Test fixtures

`gridcraft-margin` has two helper modes besides `--margin-editor`:

- `--new <out.xlsx> [commands.json]` writes an empty workbook, or one made by running a JSON array of `[command, params]` pairs on it. `templates/empty.xlsx` comes from `--new` with no commands.
- `--inspect <file> [range]` opens a file as GridCraft does and prints its sheet names, then the cells of `range` (the used range by default) with formulas, then the same cells as shown.

## What the files do

- `app/src/editor.rs` implements `margin_editor::Editor` for one document: one `SheetApp` per document, headless (`framework::install_headless`), drawn by `margin-editor`. It is ported from Band's `editor.rs`, without Band's compact layout and HTML preview.
  - The title bar and the File tab with its Backstage view are off through GridCraft's own `Chrome` switch. The ribbon, formula bar, grid, sheet tabs and status bar stay.
  - Single-document mode is on (the vendored change). The editor opens and replaces its workbook with `SheetApp::host_run`.
  - GridCraft's own Save (⌘S inside the grid, the Save button) asks Margin to save. Nothing is written anywhere else.
  - `save` saves the workbook as it is. A cell still being typed into is not part of the save until the person finishes it, so the save after an agent turn never ends what the person is typing.
  - `save` and `encode` use the session's `file.saveBytes`, which does not store the scroll position, so a history snapshot of an unchanged workbook is the same bytes. `encode` keeps the last encoding while the workbook is the same.
  - The selection is the address GridCraft's tools take, for example `Budget!F5:F14`, with the sheet quoted as in a formula (`'Q1'!A1`). It carries the cells as tab-separated text (one area of up to 5000 cells) and its rectangle in view points.
  - ⌘N, ⌘O, ⌘W and ⌘F4 are dropped before GridCraft sees them. Margin handles those keys itself.
- `app/src/mcp.rs` answers MCP with GridCraft's own server (`gridcraft-mcp`). Every engine call goes through one backend, which refuses file commands that open, close, save, export, import or print, any `file.*` command with a `path`, window commands, `app.*` and the `ui.*` methods that drive or capture the window. Through `execute_command` it also refuses undo and redo and the person's interface settings (theme, interface size). It drops `window` and `doc` arguments: one editor serves one workbook.
- `app/src/tools_json.rs` prints `tools.json`, GridCraft's `tools/list` without the `window` and `doc` arguments, with `"agent": false` on `open_workbook`, `save_workbook`, `new_workbook`, `list_windows`, `screenshot`, `select`, `undo` and `redo`. Every tool sets `readOnlyHint`.
- `app/src/main.rs` starts the system font scan and redraws every document when it finishes, because GridCraft asks for no frame then.

## Known limits

- CSV files are retyped on save, as in Excel. GridCraft reads a `.csv` as values, so `01234` becomes the number 1234, and it writes the cells as shown, with CRLF line ends. Any edit rewrites the whole file that way.
- A `.csv` holds one sheet. While the workbook has more than one, saving is refused with a message saying so, rather than writing whichever sheet is showing.

- Password-protected workbooks don't open: Margin can't ask for the password yet. The tab says so and refuses to save.
- Clipboard: copy and paste inside GridCraft work, but nothing reaches the macOS pasteboard yet.
- Printing and PDF export have nowhere to go.
- Save As is not offered for spreadsheet tabs.
