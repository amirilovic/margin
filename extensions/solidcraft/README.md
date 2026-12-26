# SolidCraft trial: a 3D model in a Margin tab

This is a trial of SolidCraft (https://github.com/tangency-labs/solidcraft, MIT OR Apache-2.0) as a Margin extension for 3D printing files. It opens one STL or STEP file per tab, rotates the model with a drag, and saves the file in the format it was opened in. Issue #104 has the write-up.

**This folder must not be merged to `main`.** `scripts/ci/publish-extensions.sh` publishes every `extensions/*/margin-extension.json` on `main` to the catalog. The branch is `feat/104-solidcraft-trial` and stays a starting point for a follow-up.

SolidCraft's crates are git dependencies at tag v0.72.1, rev `485a1cbcce1cd29e85eff33975c5bfc7fcb1c2d9`. Cargo resolved them from the repo, including the egui crates under `vendor/egui/crates/` and `vendor/winit`, so no vendored copy or sparse checkout is needed. The first fetch is about 2 GB.

## Build and run

The folder is its own Cargo workspace, started from SolidCraft's `Cargo.lock` at the pinned rev, because SolidCraft pins its own egui 0.38.1 and winit through `[patch.crates-io]` (repeated in `Cargo.toml`, together with its wgpu and naga pin and its profiles). Build into the root target folder, release only:

```sh
cd extensions/solidcraft
cargo build --release --target-dir ../../target -p solidcraft-margin
mkdir -p bin && ln -sf ../../../target/release/solidcraft-margin bin/solidcraft-margin
```

Then start a Margin built with `--features capture` (`cargo build --release -p margin --features capture --target-dir target` at the repo root), with a folder that holds a symlink `solidcraft -> <worktree>/extensions/solidcraft` as the extensions folder and a temporary home:

```sh
MARGIN_HOME=$(mktemp -d) MARGIN_EXTENSIONS_DIR=<folder with the symlink> ./target/release/margin extensions/solidcraft/fixtures/bracket.stl
```

`bin/` is not in git. Rust 1.100.1 builds it; SolidCraft pins 1.99.1 and no change was needed.

Gates:

```sh
cargo fmt --all --check
cargo clippy --release --target-dir ../../target -p solidcraft-margin -p margin-editor --all-targets -- -D warnings
cargo test --release --target-dir ../../target -p solidcraft-margin -- --test-threads=1
```

Run the tests on one thread: `SolveApp::new` installs process-wide tables and marks its thread as the window thread.

## What the files do

- `app/src/editor.rs` implements `margin_editor::Editor` for one document, with one `SolveApp` per document. Margin sends the bytes, which go under the file's own name into a per-document temporary folder and open with `open_path_with`. Nothing is read at the original path. `save` and `encode` export with SolidCraft's `file.export_stl` or `file.export_step`, in the format the file was opened in, and return the bytes. A `.solidcraft` design is never written.
- `is_dirty` compares the design (`session.doc`) with the design as of the open or the last save Margin took. SolidCraft calls an imported file unsaved (`Session::is_dirty` is true after the import), so its own flag is not used. A rotate or zoom does not change the document.
- ⌘S inside the view asks Margin to save. ⌘N, ⌘O, ⌘W and ⌘F4 are dropped before SolidCraft sees them.
- A left-button drag orbits (`preferences.nav_button_map["left"] = "orbit"`), because Margin gives a drag and a trackpad only the left button.
- `set_theme` sets SolidCraft's `dark` and `light` themes. `selection` is `None`. `mcp` answers with an error: the trial has no tools.
- `app/src/model.rs` holds the open and export code that the editor and `--inspect` share. `app/src/state.rs` keeps SolidCraft's state folders in a temporary folder.
- `solidcraft-margin --inspect <file>` opens a file through that code, exports it the way a save does, opens the result, and prints what each holds (bodies, faces, bounding box, volume; triangle counts for STL).
- `solidcraft-margin --make-fixtures <dir>` writes `fixtures/` (see below).
- `fixtures/` holds `bracket` (a 40 x 30 x 10 mm plate with an 8 mm hole) and `spacer` (a ring, 24 mm outside, 10 mm inside, 12 mm high) as STL and STEP. They were made with SolidCraft's own commands and are under 1 MB each.

## Trimming SolidCraft's screen

`app.embed_editor = true` is SolidCraft's own switch for a host that owns the files and the window. It removes the application bar (title bar, document tabs, File menu, Donate and Discord chips, Report a bug, settings, help) and the start page, and leaves New, Open, Save and Close to the host. `MARGIN_SOLIDCRAFT_CHROME=full` turns it off, for a picture of SolidCraft's screen as it comes. `MARGIN_SOLIDCRAFT_CHROME=viewer` also hides the Browser and the History bar through `ui.show_browser` and `ui.show_timeline`. The write-up lists each part.

## State SolidCraft writes

| What | Where | In the trial |
| --- | --- | --- |
| Autosave and recovery copies | `~/Library/Application Support/SolidCraft/recovery` | The library has no autosaver until the desktop app sets one (`SolveApp::autosave` is `None`). `SOLIDCRAFT_RECOVERY_DIR` points to a temporary folder anyway. |
| Crash reports | `.../SolidCraft/crashes` | Installed by the desktop app only. `SOLIDCRAFT_CRASH_DIR` points to a temporary folder anyway. |
| Preferences | the desktop app's eframe storage | Not read or written. Defaults apply, with the left-drag orbit set in code. |
| Single-instance lock, control server | the desktop app | Not started. `SOLIDCRAFT_CONTROL_DIR` points to a temporary folder anyway. |
| Update check, usage statistics | network | `Services::http_get` and the other HTTP services are `None`, and `solidcraft-ui-egui` is built without `usage-stats`. `SOLIDCRAFT_UPDATE_CHECK=0` and `SOLIDCRAFT_NO_TELEMETRY=1` are set. A run showed no open sockets. |
| Staged files | `$TMPDIR/margin-solidcraft-<pid>/doc-<n>` | The input and the export of each document, removed when the document closes. An empty `margin-solidcraft-<pid>` folder stays when Margin kills the process. |
| Log lines | stderr | Margin shows them in its own log. |

A run with a temporary `MARGIN_HOME` created no SolidCraft folder under `~/Library` or `~/.local`.

## Changes from editors/margin-editor

`margin-editor/` is a copy of `editors/margin-editor` at origin/main (a8dae22). Each change below can move into the shared crate in a follow-up.

- egui and egui-wgpu are `0.38`. wgpu stays `30`, and the `[patch.crates-io]` makes it SolidCraft's. The only source change for 0.38 is `egui::ColorImage` (`pixels()` and `resolution()` replace the public fields). `run_ui`, `Renderer::new`, `update_buffers` and `render` compiled unchanged. SolidCraft's egui fork worked with the copy.
- `gpu/macos.rs` keeps the `wgpu::Instance` and `wgpu::Adapter` and takes the device request from a new `Options::device_request` (`None` keeps wgpu's defaults). The trial passes `solidcraft_viewport_gpu::window_device_request`, which adds the depth and sampling features the viewport needs.
- `doc.rs` keeps each document's renderer in `Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>`, builds one `egui_wgpu::RenderState` per document, and calls the new `Editor::set_render_state` once after the document is made. The frame order already matched SolidCraft's window painter (`crates/window-gpu/src/painter.rs`): the target is chosen first, then textures, then `update_buffers` (which runs the callbacks' `prepare`), then the render pass. No reorder was needed.
- `frame_log.rs`: with `MARGIN_EDITOR_FRAME_LOG=<path>`, one JSON line per frame (`wall_ms`, `egui_ms` for `ctx.run_ui`, `render_ms` for tessellation, upload, pass, submit and the GPU wait, `total_ms`, `events`, `since_open_ms`) and one `open` line with `open_ms`. Off, a frame pays one atomic load.
- The Windows files, the Windows target section and the `cfg(windows)` module lines are deleted. The trial is macOS only.

## Measuring

```sh
MARGIN_EDITOR_FRAME_LOG=/tmp/frames.jsonl MARGIN_HOME=$(mktemp -d) MARGIN_EXTENSIONS_DIR=<folder> \
  MARGIN_CAPTURE='bwait;wait:1500;drag:400,500,410,500;wait:16;...;quit' ./target/release/margin <file>
footprint <pid of solidcraft-margin>; ps -o rss= -p <pid>
cargo build --release --target-dir ../../target -p solidcraft-margin --timings
```
