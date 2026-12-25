# DeckCraft presentations

DeckCraft's presentation editor as a Margin extension. Margin starts `deckcraft-margin --margin-editor`, one process for every presentation tab, and shows each presentation in its tab. The extension opens and writes `*.pptx`, and Margin's "+" menu creates a new presentation from `templates/presentation.pptx`.

DeckCraft's crates are git dependencies pinned at the v0.20.0 release, rev `99f845c69138`. One crate, `deckcraft-ui-egui`, is vendored with a patch that adds an embedded editor option; `vendor/PATCHES.md` has the diff. Band's DeckCraft extension pins an older rev (DeckCraft 0.15); this one uses the release the build plan names.

## Exports

File > Export, the chat's `export_formats` and `margin export <file> --list` offer seven formats, from the manifest's `exports`, in this order: `pdf` (PDF), `pdf-notes` (PDF with speaker notes), `pdf-hidden` (PDF with hidden slides), `html` (Web page), `html-hidden` (Web page with hidden slides), `png` (PNG of the current slide) and `png-all` (PNG of all slides, a ZIP). They go through Margin's shared export, so the menu, the agent and the CLI get the same file and warnings. Every format exports the presentation as it is in memory, so unsaved edits are in it. None of them saves, marks the file dirty or touches the undo stack. DeckCraft's own `export` MCP tool stays refused; the agent uses Margin's `export_document`.

- PDF is DeckCraft's PDF writer: one page per slide at the slide's size, with a text layer. Hidden slides are left out, except in `pdf-hidden`. Speaker notes are not in `pdf`, `pdf-hidden` or the web pages.
- `pdf-notes` is one portrait page per visible slide, the slide above its speaker notes.
- The web page is one offline file. Each slide is a PNG of about 1920 px in an `<img>`, so text is not selectable, and a 50-slide deck can pass 20 MB. The viewer keeps the slide fitted on a black window. Right, Space and a click go forward, Left goes back, a swipe left or right goes forward or back (at least 40 px), Home and End jump, F and the Full screen button toggle full screen, and the counter reads "N / total". The controls fade after 2.5 seconds without the pointer moving. It has one inline script, allowed by its hash in Margin's CSP, and no network use. The script is `app/src/viewer.js`.
- The web page shows each slide's final state and plays nothing. It adds a warning for the slides with animations, transitions, videos (shown as a still picture) and audio (left out), naming the slide numbers. The PDF formats and the PNG formats do not.
- `png` is the slide that is current in Margin, hidden or not, at 2x (DeckCraft's export scale, cut when the slide would pass the renderer's largest picture). `png-all` is a ZIP of `Slide N.png`, N the slide's place in the deck, without hidden slides.
- A font the presentation uses that is not on this Mac adds one warning that names it, in every format.
- An empty deck fails with "the presentation has no slides". A format without hidden slides fails when every slide is hidden.

The render runs on a worker thread from a snapshot of the presentation (`Editor::export_job`), so a large deck does not stall frames. `app/src/export.rs` has the formats, the page and the ZIP, and `app/src/editor_export_tests.rs` has the tests. A test checks that the ids in the manifest and in `export.rs` match, because Margin lists formats from the manifest.

## Build and run

This folder is its own Cargo workspace with DeckCraft's `Cargo.lock`, because DeckCraft pins forks of egui, winit and krilla through `[patch.crates-io]` and a newer egui than the rest of Margin. Build into the root target folder:

```sh
cd extensions/deckcraft
cargo build --target-dir ../../target -p deckcraft-margin
mkdir -p bin && ln -sf ../../../target/debug/deckcraft-margin bin/deckcraft-margin
cargo run --target-dir ../../target -p deckcraft-margin --bin tools-json > tools.json
```

Then start Margin with this folder's parent as the extensions folder:

```sh
MARGIN_EXTENSIONS_DIR=$PWD/extensions ./target/debug/margin deck.pptx
```

`bin/` is not in git. The manifest names `bin/deckcraft-margin`.

Gates for this workspace:

```sh
cargo fmt --all --check
cargo clippy --target-dir ../../target --all-targets -- -D warnings
cargo test --target-dir ../../target -p deckcraft-margin
```

The vendored crate is a `[patch]`, not a member, so these gates leave it alone: it keeps DeckCraft's own lints and formatting (`vendor/deckcraft-ui-egui/rustfmt.toml`).

## Test fixtures

`deckcraft-margin` has two helper modes besides `--margin-editor`:

- `--new <out.pptx>` writes a new presentation with one title slide, as DeckCraft's File > New makes it. `templates/presentation.pptx` is made this way.
- `--inspect <file>` opens a file as DeckCraft does and prints its slides as JSON lines: the index, the layout, and each shape's id, name and text.

## What the files do

- `app/src/editor.rs` implements `margin_editor::Editor` for one presentation: one `SlideApp` per presentation, headless (`framework::install_headless`) and embedded (`SlideApp::set_embedded`), drawn by `margin-editor`. It is ported from Band's `editor.rs`, without Band's compact layout and HTML preview. Saving always encodes `.pptx`. `encode` keeps the last encoding while the presentation is unchanged, so history snapshots of an unchanged presentation are equal. Light and dark follow Margin through DeckCraft's `view.dark`. Dropped files never reach DeckCraft: Margin opens them as tabs.
- The selection is the first selected shape, addressed as `slide<index>!<shape id>` (the slide index from 0, as `inspect_slide` takes it). The label is `Slide 2 · Title`: the slide number from 1, then `Title` or `Subtitle` for those placeholders, otherwise the shape's name. It carries the shape's bounds in slide points, and in view points while Normal view shows the slide. A shape inside a group reports no bounds.
- Slide shows play in Margin's presentation mode (`present` in `designs/PROTOCOL.md`). DeckCraft asks its window to go full screen when a show starts, `margin-editor` turns that into `present`, and Margin shows only this tab's surface, full screen. The editor reports one display, so the show plays without Presenter View, which DeckCraft would otherwise draw over the slides.
- `app/src/mcp.rs` answers MCP with DeckCraft's own server (`deckcraft-mcp`), ported from Band's `mcp.rs`. It refuses `new_presentation`, `open_presentation`, `save_presentation`, `export` and `call_app`, `run_command` or `batch` steps that run a `file.*` command other than `file.info` and `file.render`, and steps that start a slide show (`show.start`, `show.fromStart`, `show.fromCurrent`, `show.presenter`, `view.reading`). A show that any other agent call starts is ended at once.
- `app/src/tools_json.rs` prints `tools.json`, DeckCraft's `tools/list` with `"agent": false` on the tools above and on the window-driving `pointer`, `key`, `select_tool` and `screenshot`, and `"agent": true` on `inspect_document`, `inspect_slide` and `type_text`, which Margin's name rules would otherwise hide. Every tool sets `readOnlyHint`.

## The embedded editor patch

`SlideApp::set_embedded(true)` keeps the ribbon (without its File tab), the slide thumbnails, the task panes, the canvas, the notes and the status bar. It drops the title bar row (Quick Access Toolbar, title, search, Present, Comments, the appearance toggle) and the File tab's view, which is also DeckCraft's start screen. Commands that create, open, switch, close, save as, export or recover files, or open other windows, are refused, so no shortcut, menu, palette entry or control call reaches them. DeckCraft's own Save becomes a save request to Margin. DeckCraft has no built-in AI agent, so there is nothing to turn off there. Details and the diff are in `vendor/PATCHES.md`.

## Known limits

- Clipboard: copy and paste inside DeckCraft use egui's events, but nothing reaches the macOS pasteboard yet.
- Save As is not offered for presentation tabs.
- A shape inside a group, or a rotated shape, has no exact rectangle: the group's shapes report none, and a rotated one reports its unrotated box.
- Presenter View is not offered: it needs a second window.
- Fonts. DeckCraft's release builds embed fonts from storytold's `craft-fonts` (`CRAFT_FONTS_DIR` at build time), including Inter, its default theme font. This build does not, so a deck in Inter is drawn with a similar font and DeckCraft says so in a notice.
