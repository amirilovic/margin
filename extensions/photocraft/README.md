# PhotoCraft images

PhotoCraft as a Margin extension. Margin starts `photocraft-margin --margin-editor`, one process for every PhotoCraft tab, and shows each file in its tab. The extension opens and writes `*.psd *.png *.jpg *.jpeg *.webp *.tif *.tiff`.

With the extension installed, a PNG, JPEG, WebP or TIFF opens in Margin's Preview (the manifest sets `"preview": true`) and Edit starts PhotoCraft on the same file, in the same tab, with the same chat. A PSD has no preview and opens in Edit with its layers. Without the extension, images open in the media preview as before. Preview draws the unsaved edited bytes, upright.

## What a tab shows

A tab is an editor for one file: PhotoCraft's toolbox, canvas, panels (Layers, Properties, History and the rest) and status bar. It shows no title bar with menus, no document tab strip and no Home screen.

PhotoCraft opens, creates, switches or closes no file of its own. The commands for that are refused however they are asked for: shortcuts, the command palette, panels, MCP calls and played actions. `vendor/PATCHES.md` lists them. A file dropped on the tab is not taken by PhotoCraft. Margin opens it as its own tab.

PhotoCraft's agent link is off: no settings are read, no control port opens and no connection file is written. Margin's chat edits the image through PhotoCraft's MCP tools. `tools.json` lists them. `doc_inspect`, `command_list`, `command_run`, `command_batch`, `render_preview`, `jobs_list` and `jobs_cancel` are for agents. The tools that open, place, export, save or close a file, list sessions or folders, or drive the window with pointer input have `"agent": false`. `src/mcp.rs` refuses them for any caller, and refuses under every other tool any command the embedded mode blocks and any call that names a file on disk.

## Saving

An unchanged document saves as the bytes the file has, so opening and saving a PNG, JPEG or PSD does not rewrite it. After an edit, the file is written in its own format by `photocraft_io::export`.

PNG, JPEG, WebP and TIFF keep one plain raster layer. A document with more layers, or with a layer a flat file cannot hold as it is, is not written. The tab shows PhotoCraft's alert with Flatten and Save and Cancel, and Margin shows the sentence `great-wave.jpg has 4 layers and JPEG keeps one. Flatten and save, or export a .psd to keep them.` Flatten and Save flattens as one undo step and saves. A PSD keeps its layers.

## The selection

The chip in Margin's chat reads "Selection W × H" with a pixel selection and "Canvas W × H" without one. Its address is `{"x":..,"y":..,"width":..,"height":..}`, the parameters of PhotoCraft's `select.rect`.

## Build and run

This folder is its own Cargo workspace with PhotoCraft's `Cargo.lock`, because PhotoCraft pins forks of egui and winit through `[patch.crates-io]`. Build into the root target folder:

```sh
cd extensions/photocraft
cargo build --target-dir ../../target -p photocraft-margin
mkdir -p bin && ln -sf ../../../target/debug/photocraft-margin bin/photocraft-margin
cargo run --target-dir ../../target -p photocraft-margin --bin tools-json > tools.json
```

Then start Margin with this folder's parent as the extensions folder:

```sh
MARGIN_EXTENSIONS_DIR=$PWD/extensions ./target/debug/margin extensions/photocraft/fixtures/photo.jpg
```

`bin/` is not in git. The manifest names `bin/photocraft-margin`.

Gates for this workspace:

```sh
cargo fmt --all --check
cargo clippy --target-dir ../../target --all-targets -- -D warnings
cargo test --target-dir ../../target -p photocraft-margin
```

`editors/margin-editor` is a path dependency, not a member, so `cargo clippy` compiles it without linting it. Lint it as `extensions/figcraft/README.md` describes.

## Known limits

- The image clipboard is off. Copy and paste of pixels between PhotoCraft and other apps does nothing. Copy and paste inside one document works, and so does text. No Linux clipboard module is included, because PhotoCraft's clipboard hook is private.
- PhotoCraft's History panel flattens a layered PNG when it restores a state that came from a flat file. Undo and redo through Edit or the agent are not affected.
- Open and Save As are refused. Export works for the agent and `margin export` in three formats: `png`, `jpeg` and `psd`. PNG and JPEG hold the visible layers flattened at the document's size, PNG keeps transparency, and JPEG puts transparent areas on white and says so in the export's warnings. PSD keeps the layers. Warnings from `photocraft_io::export` pass through unchanged. An export works on the current document, edits not yet saved included, and changes nothing in the tab. The JPEG format has a `quality` option, a whole number from 1 (smallest file) to 100 (best picture), default 90, which is PhotoCraft's own. The agent passes it as `options.quality` in `export_document`, and `margin export photo.png --format jpeg --option quality=40` passes it from the command line. PhotoCraft declares `export.file`, so every export, whatever its size, is encoded on a worker thread and written straight into the temporary file Margin names next to the target. No export travels over the control channel, and a layered PSD over 64 MiB exports. The agent's `command_run` refuses PhotoCraft's own export commands (`file.export.*`, `file.saveAs`, `layer.exportAs`, `layer.quickExportAsPng`) with Margin's export sentence, and `command_list` keeps them as rows with `enabled: false` and `blockedBy: "margin"`.
- File > Export opens PhotoCraft's own Export As screen in the tab (`exportScreen` in the manifest). On a Preview tab Margin switches to Edit first. PhotoCraft's Export As shortcut (Cmd+Alt+Shift+W), the command palette and Layer > Export As open the same screen. Format, quality, size and the other fields are PhotoCraft's. Pressing Export asks Margin's Save panel for the file, with the document's name and the format's extension, and writes it through Margin. Nothing is written until the panel is confirmed. The open file is never the target: choosing it fails with a sentence in PhotoCraft's status. The screen writes one file. Folder exports (Scale All with several sizes, several layers, Layers to Files and the like) are answered cancelled without a panel, and Save for Web, Save As and printing stay refused. The agent does not use the screen. It calls `export_document`.

## What the files do

- `app/src/editor.rs`: one embedded `PhotocraftApp` per document, open, save, encode, selection.
- `app/src/mcp.rs`: PhotoCraft's MCP server over the app's control handler, and its refusal list.
- `app/src/files.rs`: PhotoCraft's file service over Margin's file panels.
- `app/src/tools_json.rs`: writes `tools.json`.
- `vendor/`: the patched `photocraft-ui-egui`. `vendor/PATCHES.md` describes it and has the diff.
- `fixtures/`: `make_fixtures.py` writes `photo.png`, `photo.jpg` and a 12 megapixel `big.jpg`. `layered.psd` comes from the `write_fixtures` test.
