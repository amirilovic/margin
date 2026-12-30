# Margin extensions

Status: proposal for approval, 22 December 2026. Nothing in this file is built for the new types yet. The surface type is what `PROTOCOL.md` describes and what the five ArtCraft editors use today. The numbers come from the spike in `spikes/component/` (see its `README.md` for method and raw results).

## What this document decides

Margin has three types of extension. Every editor built into the core today becomes an extension of one of them, ships inside the app, works offline on first launch and updates from the catalog without a new Margin.

| Type | Runs | Who draws | For | Editors that use it |
|---|---|---|---|---|
| Component | WebAssembly inside Margin, through a versioned interface | Margin. The extension returns descriptions: blocks, decorations, menus, panels, commands for core elements | Text formats, light editors and views | Code and plain text, Markdown, media preview |
| Web | HTML in the system web view, a component the core owns | The web view | HTML, web based editors, previews of web content | HTML |
| Surface | Its own process | The extension, into a shared GPU surface | Heavy editors | FigCraft, WordCraft, GridCraft, DeckCraft, PdfCraft (unchanged) |

The core owns tabs, chat, agent, history, the layout system, the UI components, the text editing component, the media elements and the web view. An extension never gets a private way into the core. When a move needs something the core lacks, the core gets a general capability, and this document lists it (see "General capabilities the moves add").

No format-specific parts in the core. `scripts/ci/core-names.sh` enforces it in CI: core code outside tests, fixtures and marked migration data may not name a bundled extension, its editor ids or its file types.

### Decisions from the issue and where this document respects them

| Decision | Where |
|---|---|
| The core owns tabs, chat, agent, history, layout, UI components, text editing component and web view | This section, "Text formats", "Core media elements" |
| Component extensions send small changes for documents. Full trees with a keyed diff are for small UI only. The core draws a keystroke without waiting | "Component type", interface and "Measurements" |
| User HTML runs in a sandboxed frame with no access to the bridge | "Web type", permissions |
| System web view, never CEF | "Web type" |
| No format-specific or macOS-specific parts in the interface, no private shortcuts, including for the default extensions | "Component type", interface, and "General capabilities the moves add" |
| No dylib extensions | "Packaging", all three types |

## Shared parts

### Manifest

Every extension has `margin-extension.json` at the root of its folder. Two fields are new. Every other field keeps its meaning from `PROTOCOL.md`.

```json
{
  "id": "markdown",
  "name": "Markdown",
  "version": "1.0.0",
  "type": "component",
  "marginApi": 2,
  "description": "Markdown with blocks edited in place, tables and Mermaid diagrams.",
  "contributes": {
    "fileEditors": [{
      "id": "editor",
      "label": "Markdown",
      "selector": ["*.md", "*.markdown"],
      "default": true,
      "text": true,
      "create": [{ "label": "Markdown", "extension": "md", "init": "empty", "order": 10 }]
    }],
    "fileTypes": [{
      "selector": ["*.md", "*.markdown"],
      "badge": { "letter": "M", "color": "#6e7781" },
      "category": { "label": "Markdown", "order": 10 }
    }]
  },
  "component": {
    "module": "markdown.wasm",
    "world": "margin:ext/blocks-editor@0.1.0",
    "modules": {
      "mermaid": { "module": "mermaid.wasm", "world": "margin:ext/figure@0.1.0" }
    },
    "limits": { "memoryMb": 256 }
  },
  "permissions": []
}
```

- `bundled: true` marks a default extension. `scripts/package-extensions.sh` copies it to the catalog entry, and `scripts/bundle.sh` unpacks every bundled entry into the app.
- `type` is `component`, `web` or `surface`. A manifest without it is a surface extension, so every existing manifest stays valid.
- `marginApi` names the generation of the host contract. `1` is the surface protocol as it is today. `2` adds the component and web runtimes. Margin loads an extension only when it knows its `marginApi`, and an older Margin shows "Needs a newer Margin" on the extension's row instead of failing.
- `text: true` on a file editor says the file is UTF-8 text and the core keeps its bytes (see "Text formats"). Without it the extension owns the document, as surface extensions do.
- `textStyle` on a text editor (`"code"`, also when missing) says how the core shows the editor's source: line numbers, no soft wrap and indent guides, at the code size. `"prose"` is still accepted from extensions made for an older Margin and shows as code. Markdown, HTML and the code editor ask for code.
- `figure` on a text editor of a component extension names a module of `component.modules` whose world is `margin:ext/figure`. The module draws the whole text of the file as the editor's rendered view, with zoom and pan, next to the source. A name that is not a figure module of the extension logs a warning, and the editor opens its files as plain text with no rendered view.
- `preview: true` on a web editor with `text: true` gives its tab a Preview next to Edit and Source. Edit is the editable page, and Preview shows the page as a browser does, with nothing of the editor drawn on it. The core tells the page which one is on with the `view` message. Without it the tab has Rendered and Source.
- `preview: true` on a surface editor gives the tabs of its media types a Preview next to Edit, with no Source. The media preview draws it and the editor starts on Edit (see "An editor with a preview").
- `component` (component type) names the WebAssembly module and the interface world it implements, extra modules the core loads on demand (`modules`, each with its own world), and the memory it asks for. The core clamps `memoryMb` to its maximum (512). A component extension that only contributes languages, such as Code, has no `component` block. Deadlines are the core's and not the extension's to set.
- `web` (web type) names the entry page, for example `{ "entry": "index.html" }`.
- `permissions` lists capabilities beyond the type's defaults (see each type). Margin shows them on the extension's row before install.
- `contributes.fileEditors[].exports` lists the formats an editor can export its document to. Each entry is `{ "id", "label", "extension", "mediaType" }`. `id` is lowercase letters, digits and `-`, unique in the editor, and it is what the protocol, the chat tool and `margin export --format` use. `label` is what the File menu and listings show, `extension` is the file extension without the dot and `mediaType` is required. An entry with a missing or bad field, or a duplicate id, is skipped with a warning and the others load. A surface editor makes the bytes in its own process (`PROTOCOL.md`, section 8). A component or web editor makes them in an exporter module (see "Exporter module"), so it keeps its formats only when it is a text editor (`text: true`) and its extension has an `exporter`. Otherwise the editor loads with the warning "<editor>: exports need an exporter module; ignored" (or one that names the missing `text: true`) and the field is ignored.
- `contributes.fileEditors[].exports[].options` lists the options of a format. Each entry is `{ "id", "label", "description"?, "type", "default", ... }`. `type` is `boolean`, `integer`, `number` or `choice`. An `integer` or `number` may have `min` and `max`, and a `choice` has `choices`, a list of strings. `default` has the option's type and is inside its limits. A boolean without a `default` is false, and every other type needs one. `id` is lowercase letters, digits, `-` and `_`, unique in the format. `description` is one sentence. A bad option is skipped with a warning and the others load. The chat's `export_formats` and `margin export --list` show the options, `export_document` takes `options`, and `margin export --option id=value` sets one. Margin refuses an unknown id or a bad value with `not_supported` before the editor hears of it.
- `contributes.fileEditors[].exportScreen: true` (surface editors) says the editor shows its own export screen. When its process also declares `export.screen` in `hello`, File > Export is one "Export..." item that sends `showExport`, in place of the list of formats. A tab that shows its Preview has the item too, and choosing it switches the tab to Edit first (`PROTOCOL.md`, section 8). A process that does not declare `export.screen` keeps the list. An older Margin ignores the field and the options.
- `contributes.fileEditors[].imports` (surface editors) lets the agent import files into the document by path: `{ "tool": "<name>", "into": "<one sentence>"? }`. Margin then adds the chat tool `import_files { paths, into? }` to the tab's tools, marked `"agent": true` and not read-only. `tool` names the editor's own import tool, which `tools.json` must mark `"agent": false`, so only Margin calls it. `into` is one sentence that says what the tool's `into` argument means in this editor, and it becomes that argument's description. A field that is not an object or has no `tool` loads with a warning and no import tool, and so does a field on a component or web editor. An older Margin ignores the field.
- The editor's import tool takes `{ "paths": [absolute canonical paths], "into"?: <string or integer, passed unchanged> }`. It reads the files and neither changes, moves nor copies them. It makes the whole call one undo step. It answers one JSON object as text, `{ "items": [{ "path", "id", "name", "kind" }], "failed": [{ "path", "reason" }] }`. Margin returns that object to the agent with its own per-path failures put in front of `failed`, and passes other fields through. An answer that is not a JSON object goes back unchanged. The path rules are in `PROTOCOL.md`, section 7.
- `exporter` (component and web types) names the exporter module: `{ "module": "export.wasm", "world": "margin:ext/exporter@0.1.0", "memoryMb": 256 }`. One module serves every text editor of the extension that lists `exports`. The file must exist in the archive, and `scripts/package-extensions.sh` checks it. `memoryMb` is optional and clamped like the editor's. A surface extension that names an `exporter` loads with a warning that its exports are ignored.
- `contributes.languages` declares a language contribution (see "Language contributions").
- `contributes.fileTypes` says how the core labels a file type (see "File types").
- `contributes.keybindings` binds keys to action ids inside the extension's own key context (see "Focus and shortcuts" under each type).
- `executable` exists for surface extensions only. A component or web extension that names one is refused, so there are no dylib or native code extensions outside the surface type's own process.

### File types

The core shows a file type in four places: the badge on a tab, the chips and drop area of the start screen, the "+" menu and Settings › Extensions. It holds no list of types for these. Each extension declares its own in `contributes.fileTypes`, and the "+" menu entries come from `create`.

```json
"fileTypes": [
  { "selector": ["*.rs"], "badge": { "letter": "R", "color": "#b7410e" },
    "category": { "label": "Code", "order": 30, "inSentence": "code" } },
  { "selector": ["*.yaml", "*.yml"], "category": { "label": "Code", "order": 30, "inSentence": "code" } }
]
```

- `selector` has the syntax of a file editor's selector: `*.ext` for a file extension, any other string for an exact file name. Extensions match without regard to case. An entry may name types that no editor of the extension opens. Those are display only: they give a badge and a chip, and never decide which editor opens a file.
- `badge` is one or two characters and a `#rrggbb` colour. A letter of any other length, or a colour that is not `#rrggbb`, logs a warning and drops the badge. A type without a badge gets the neutral one, "F" on `#6e7781`.
- `category` is the start screen chip. `label` is what the chip says, `order` places it among the chips (lower first, ties by label), and `inSentence` is how the drop area's sentence names the category when the label does not fit there, such as "code" for "Code". A type without a category is under the "Other" chip, which is always last.
- `media` (`image`, `video` or `audio`) makes the type one the media preview shows, as that kind. It is read for the editor whose component world is `margin:ext/media-view`. A type without it is not shown in the preview, so an older media manifest still loads.
- `magic` is the check the preview makes on the first 8 KiB of a file before it claims one of the type. It is a list of alternatives, and each alternative is a list of tests that must all pass. A test is `{ "offset": 4, "hex": "66747970" }`, which compares the bytes at the offset, optionally with `"mask": "f6"` of the same length as `hex` (a byte matches when `byte & mask` equals the `hex` byte), or `{ "xmlRoot": "svg" }`, which holds when the first element of the XML is `<svg`, after an optional declaration, comments and a doctype. A file that passes no alternative falls through to the next editor that claims the type, then to the catalog's install card, then to plain text or the no-editor screen. A type with `media` and no valid `magic` alternative is not shown in the preview. A file that does not exist yet has no first bytes and does not pass.
- `noEditorDetail` is the line the no-editor card shows for the type, for example "macOS can't play this file in Margin.". A type that sets it also gets the card's "Open with default app" button. It is for types macOS cannot play, which no editor opens.
- The drop area's sentence ("Markdown, code, HTML, diagrams, images, video and audio open right away.") lists the categories of the types that the extensions with `bundled: true` open, in chip order. Its four sample badges are the badges of the first type of each of the first four categories.
- When more than one declaration covers a type, a loaded extension wins over a catalog entry that is not installed, and that wins over the core. Among loaded extensions the one loaded later wins, as for editors. The core declares only plain text (`txt` and `text` with a "T" badge, `txt`, `text` and `log` under the "Text" chip at order 20).
- Margin builds this table once and builds it again when an extension is installed, updated or removed, or when the catalog changes. A badge is one hash map read.

The chips the bundled extensions declare, by `order`: Markdown 10, Text 20 (the core), Code 30, HTML 40, Documents 50, Spreadsheets 60, Presentations 70, PDF 80, Images 90, Video and audio 100, Boards 110. "Other" has no number and sorts last.

A `create` entry has two more optional fields.

- `group` puts the entry in a submenu of the "+" menu with that label, for example "Code file". The submenu is one row of the main list, where its first entry would be.
- `order` is a number, 1000 when missing. Entries sort by `order`, then by the order the extensions loaded in. The core's own "Plain text" entry has order 20. An entry with no `order` comes after every entry that has one, behind a separator.

The bundled extensions use 10 for Markdown, 40 to 46 for the code languages and 50 for the web page. A `template` is a file in the extension's folder, so the HTML extension ships `templates/page.html` for a new web page.

An older Margin ignores these fields, so adding them to a manifest changes nothing there.

### Catalog entry

The catalog keeps the shape from `PROTOCOL.md`. Four additions.

- `type` and `marginApi`, copied from the manifest, so Margin can decide before download whether it can run the extension.
- Component and web archives are the same on every platform, so they sit under the platform key `any`. A surface extension keeps `macos-arm64`.
- `bundled: true` on the entries of the four default extensions, so Settings can mark them as included and the packaging script knows to copy their latest version into `Margin.app`.
- `fileTypes`, copied from the manifest, and `group` and `order` on each `create` entry. Margin uses them for the badge and chip of a file whose extension is not installed, and for the "More" submenu. An older entry without them still works: its types get the neutral badge and the "Other" chip.

```json
{
  "id": "markdown",
  "name": "Markdown",
  "version": "1.0.0",
  "type": "component",
  "marginApi": 2,
  "bundled": true,
  "selector": ["*.md", "*.markdown"],
  "platforms": { "any": { "url": "markdown-1.0.0-any.tar.gz", "sha256": "…", "size": 412004 } }
}
```

### Default extensions

The four default extensions are Code, Markdown, HTML and Media preview. They are ordinary extensions with two differences. Their folder ships inside the app, and Margin treats that folder as an installed version.

- `scripts/bundle.sh` copies each default extension's unpacked folder to `Margin.app/Contents/Resources/extensions/<id>/<version>/`. The version is the one `scripts/package-extensions.sh` just packed, so the bundle and the catalog agree.
- At start Margin lists installed extensions from two places, the support folder and the bundled folder, and takes the highest version of each id. Nothing needs the network, so a fresh Margin with an empty `MARGIN_HOME` and no network opens `.md`, `.html`, `.rs`, image, video and audio files.
- A higher version in the catalog updates a default extension through the same update path as any other (T21). The new version goes to the support folder, the old support folder version is deleted, and the bundled version stays in the app untouched. If a version in the support folder fails to load, Margin falls back to the bundled one and shows the failure on the row.
- Remove is not offered for the bundled version. Updating and then removing the update returns to the bundled version.
- Settings › Extensions lists the four in the same list as the others, without a remove button. The separate "Built in" list goes away. A row for an editor that has not moved yet shows as included with no actions, until its commit turns it into a real extension.
- `opens_with` keeps its meaning. A default extension's editor ids are `markdown.editor`, `html.editor`, `code.editor` and `media.viewer`. The old built-in ids (`markdown`, `html`, `preview` and the code languages) map to them when read from `settings.json`, so a person's choice survives the move. The map is migration data in `editors/mod.rs`; no editor registers under an old id.
- The core's editor registry starts empty and is filled only from manifests. Margin with no extension loaded opens a text file as plain text and a binary file with the no-editor screen. `margin list` reports an editor's id as the registry gave it: `markdown.editor`, `html.editor`, `code.editor`, `plain`, `media.viewer` or `none`.

### Text formats

The core keeps the bytes of a text format. This is the decision that keeps the agent, history and the selection chip identical for every text extension.

- The core holds the text in its text editing component (gpui-component's editor state, as today). An extension never holds the only copy.
- An extension edits through small changes, "replace bytes `a..b` with this text". The core applies each change, records it for undo, and tells the extension about every change it did not make itself (the agent's edits, a reload from disk, undo), so the extension's own model follows.
- The agent's text tools in `crates/margin-agent/src/tools.rs` (`read_document`, `replace_text`, `insert_text`, `get_selection`) work on the core's text, so they behave the same for every text extension. History records every write as it does now. The selection chip reads the core's selection.
- Only the edited bytes change. A change the extension asks for is a byte range replacement, and the core refuses a range that cuts a UTF-8 character.
- Binary formats keep today's model, where the extension owns the document and the agent uses the extension's own tools.

Every text editor registers the same way, from its manifest, so a new text format needs no change to Margin:

- A component editor with `text: true` and no module, or a language contribution only (Code), opens its files in the core's text editor, in the language of the file.
- A component editor with `text: true` and the `margin:ext/blocks-editor` world (Markdown) opens them in the core's text editor with a blocks view next to the source.
- A component editor with `text: true` and a `figure` module opens its files in the core's text editor with the figure drawn from the whole text next to the source.
- A web editor with `text: true` (HTML) opens them in the core's text editor with its page next to the source.
- Any other editor whose runtime the core does not have is skipped with a log line that names it, and its types fall through to the next editor or to plain text.
- An editor with a rendered view and a source view adds Show Source to the View menu (⌥⌘U) and the Rendered and Source buttons. The menu item reads "Show <editor label> Source", for example "Show Markdown Source" or "Show HTML Source", and "Show Source" while the active tab has no rendered view. Margin remembers a file shown as source in `session.json` (`source_view`; sessions from before it was general call it `markdown_source`, which Margin still reads).
- A new untitled tab resolves its editor with a stand-in name `Untitled.<extension>`. The tab opens in the editor's visual view like any other file. It opens in Source only when the person left that file in Source or the view cannot start.

### Language contributions

A grammar is something any extension can ship, so the HTML extension carries its own HTML, CSS and JavaScript grammars and no extension depends on another.

```json
"contributes": {
  "languages": [{
    "id": "rust",
    "label": "Rust",
    "selector": ["*.rs"],
    "aliases": ["rs"],
    "grammar": "grammars/rust.wasm",
    "highlights": "queries/rust/highlights.scm",
    "injections": "queries/rust/injections.scm",
    "locals": "queries/rust/locals.scm",
    "injects": ["rust"]
  }]
}
```

- `aliases` lists other names a fenced code block may use for the language, such as `shell` and `console` for `bash`. The blocks view looks a fence's name up by language id, then by alias, then by the language's file extensions (`rs`, `sh`, `jsx`), in any case, across the loaded extensions. A name no language answers to is shown as plain code. The core holds no list of fence names.
- `injects` lists the ids of languages this one may contain, such as `css` in HTML. The ids resolve in the core's registry across extensions, so an injection works whichever extension ships the grammar. A language with no `grammar` is one the core's highlighter has built in (JSON), and the entry only says which files it covers.
- `grammar` is a tree-sitter grammar compiled to WebAssembly. The core loads it through tree-sitter's own wasmtime store and registers it with gpui-component's highlighter by a parser factory (`LanguageRegistry::register_parser_factory`), a public API that needs no change to gpui-component. The spike proved this for Rust (see "Measurements").
- A language contribution is data, not code the extension runs per keystroke. Highlighting stays in the core's text editing component, so the core can draw a keystroke at once and the highlight follows.
- The code extension contributes the languages the core had built in, except HTML, CSS and JavaScript, which the HTML extension contributes. After that move `crates/margin/Cargo.toml` lists no `tree-sitter-<language>` feature (a core test checks it). The only grammar left in the build is JSON, which gpui-component's highlighter compiles in itself.
- The `.wasm` files are not in git. Each extension's `build.sh` builds them with the tree-sitter CLI 0.27.3 from the crate sources pinned in `grammars.lock` (name, version, sha256 of the `.crate` file), and `scripts/package-extensions.sh` runs it. The CI runner installs the CLI (`scripts/ci/install-runner.sh`).
- A file's language comes from the first extension (highest version) whose `selector` matches. `opens_with` chooses between extensions that both open a file type. The language contribution only says how the file's text is highlighted.

### Plain text fallback

The core's text editing component opens any UTF-8 file as plain text with no language when no extension claims it. A file always opens, even with no extension installed. The registry has no built-in entry, and this fallback (`EditorKind::Text(TextKind::Plain)`, id `plain`) is the editor the tab falls back to when a component extension stops (see "Crash behaviour").

### General capabilities the moves add

The moves need these in the core. Each is general, with no format named in it.

| Capability | Why | Moves |
|---|---|---|
| A component runtime: wasmtime, one store per tab, a deadline per call, memory limits | Runs guests | Code, Markdown, media |
| The block view as a core element over a document's blocks (today's `BlocksView`, renamed in the interface to "blocks view") | Draws block documents and edits them in place | Markdown |
| Decorations on the text editing component (`TextDecorationCollection`, line decorations, spacers), already present in gpui-component | Draws spans from an extension | Code |
| Language contributions loaded from `.wasm` | Highlighting for any language | Code, HTML |
| An input transform, a call that turns an action (Enter, Backspace, a typed sign, paste) and the selection into a list of changes | Behaviours specific to a format | Markdown |
| Popover and panel descriptions drawn by the core | Slash menu, link bar, table bars | Markdown |
| A figure element that draws SVG and offers pan and zoom | Mermaid | Markdown |
| The media elements with commands and throttled state (see "Core media elements") | Controls in an extension | Media |
| A web type host: custom URL scheme, sandboxed frame, frame checked bridge | Web extensions | HTML |
| A set of core pub items that the media and block elements already have, exposed through the lib crate | The spike used them: `MediaPreview::render_stage`, `toggle_mute`, `is_muted`, `Doc::apply_splice`, `Block::shift`, `BlocksView::set_parser` | Media, Markdown |

## Component type

A component extension is a WebAssembly component that implements one of the interface worlds in `margin:ext`. The spike's v0 interface is in `spikes/component/wit/margin.wit`. Margin runs the module in wasmtime with the component model. The extension never draws, never reads the file system and never gets a window. It answers calls with descriptions that the core draws.

### Manifest

Described under "Shared parts". A component extension has `type: "component"`, a `component` block, and file editors, languages or both. Its archive holds `margin-extension.json`, the `.wasm`, grammars and queries, and the templates its `create` entries name. The executable keys do not exist.

### Lifecycle

1. Install unpacks the archive as for any extension. The module is not compiled yet.
2. The first open of a file the extension claims compiles the module. The result is cached in `~/Library/Application Support/Margin/cache/<id>/<version>/<module>-<engine>.cwasm` and loaded from there by every later open. A cache whose engine version does not match is compiled again.
3. Each tab gets its own store and instance. The core calls the constructor with the text, then `parse` (a full answer), then `edit` for each later change.
4. Closing the tab drops the store. Nothing persists in the guest between tabs.
5. An update installs the new version next to the old one. A tab open in the old version restarts on the new one from the core's text, with the selection and the undo history kept, because the core holds both. No edit is lost.

### Interface

The interface is a WIT package, `margin:ext`, with one world per kind of view. The spike has two, plus a test world.

| World | Core element | Calls the core makes | The extension returns |
|---|---|---|---|
| `blocks-editor` | The blocks view | `parse()`, `edit(change)` and `input(input)` | The blocks of the document, then splices of them, and for an input the outcome: follow-up changes, a caret, a popover |
| `figure` | The diagram figure and dialog | `render(source, theme)`, in a module of its own that imports `metrics.measure` to ask the core how wide a line of text is | SVG |
| `text-editor` (designed) | The text editing component | `edit(change)` | Decorations: ranges with a style id, line decorations, spacers. Highlighting by grammar needs no call at all |
| `media-view` | The media elements | `layout(state)`, `press(control, value)` | Controls with positions, and commands for the element |

Rules that hold for every world.

- Text is addressed in UTF-8 byte offsets of the text the core keeps. A change is `{ range, text }`.
- Every call has a deadline: 100 ms for `edit` and `input`, 5 s for open, `parse` and a diagram. The core fixes both. A guest never runs on the main thread. Each tab's store lives on its own worker thread, so the window keeps drawing while a guest works, and no call happens inside a key handler or any other input handler (a media press included).
- An answer to `edit` is a splice. It names the first block, how many old blocks it replaces, the new blocks and the byte shift for every later block. The core applies it with `Doc::apply_splice`, which also moves the later blocks.
- The core applies every edit first and tells the extension afterwards. A keystroke goes into the core's text and the core draws it in the same frame, in the text component and in the blocks view. No guest call sits in the key handler, and the core never waits for a guest. Formatting that depends on the guest (a heading's style, a table's cells, a decoration) can land a frame or more later. The spike measured a call at 0.2 ms and a splice at 0.6 ms (see "Measurements"), so a late answer is usually one frame behind.
- Every change carries the text version it produces. The core numbers its text with a counter that grows with each change, including changes it makes for undo, the agent and reloads. The worker drains the changes that are waiting before it answers, so its answer is for the newest version it knows, and the answer names that version. The core applies an answer only when that version is still the current one. An answer for an older version is dropped and never applied to newer text, because its offsets refer to text that no longer exists. A guest slower than typing catches up when typing pauses, and one answer then covers every change.
- The core keeps its own last good result between answers. In the blocks view it shifts the blocks after an edit by the length of the edit and re-flows only the edited field, as it does for a plain character today, and it replaces that result when an answer for the current version arrives. A guest that never answers leaves the document typed and saved in plain form until its deadline stops it (see "Crash behaviour").
- Input transforms (Enter, Backspace, Tab, paste, a typed `/`) follow the same rule. The core applies its default edit (a newline, a deletion, the pasted text) and draws it. It then sends the guest an `input(action, selection, version)` call on the worker. The guest answers with follow-up changes and may return a popover description, such as the slash menu. The core applies the follow-up changes only if the version still matches, and in the same undo step as the triggering edit. If the version moved on, it keeps the default result and drops the answer. The text is never lost this way, and the feature's formatting can only be late. Table editing, paste and the slash menu must work as they do today before the Markdown extension counts as done. See the A5 map for what each needs.
- Full trees with a keyed diff are for small UI only: menus, panels, the controls of a media view. A document is never sent as a tree.
- Resources have no format names. Block kinds (paragraph, heading, item, code, table, rule, image, raw, empty) are the vocabulary of a rich text document that any lightweight markup shares, not Markdown's. Another format can use the same world.

### Permissions

- A guest gets no WASI capabilities beyond the clock and random numbers. It has no file system, no network, no environment and no process.
- Memory is limited by `memoryMb` (default 256, maximum 512). A guest that grows past it traps.
- CPU is limited by the call deadline. wasmtime epochs interrupt a guest that does not return (the spike's timer advances every millisecond).
- Anything beyond that is a capability in `permissions`, granted per call and not per module. The capabilities the moves need are `files.read-sibling` (an image next to the document, read by the core on the guest's behalf, never by the guest) and `files.pick` (the core's Open and Save panels, as in `PROTOCOL.md` section 7). A guest asks, the core decides and does the work.

### Versioning

- The interface is versioned as `margin:ext@0.x.y` while it is unstable. A new function or a new field at the end of a record is a minor version. A change of an existing signature is a major one, and while the version is `0` the minor number is the breaking one.
- The manifest names the world and version the module was built for. The core links the guest against exactly that version of the interface, and supports the versions it lists in `margin_api` for as long as the generation lasts. A function the guest does not export gets the core's default (for example, `input` without an answer means "apply the default behaviour").
- A guest that names a newer interface than the core knows is not loaded, and its row says it needs a newer Margin.
- An extension's own version is independent, and the catalog compares it number by number as today.

### How it reaches the chat agent and history

- For text formats everything goes through the core's text (see "Text formats"). The agent's tools read and write the core's buffer, and every change is also sent to the guest.
- History records every write the core makes, exactly as now, because the core writes the file. Undo after an agent turn goes through the core's text, and the guest hears the undo as one more change.
- A component extension can add tools of its own. It declares them in `tools.json` (the same MCP shapes as surface extensions) and implements `tool(name, args)` in its world. The four default extensions need none. The media extension offers the agent no editor tools, as the preview does today, so the agent reads and changes the file with its own tools.
- The selection chip shows the core's selection. A guest may implement `describe(range)` to give the chip a better label, for example "Table, row 3".

### Theme

The core sends the theme tokens (colours, fonts, sizes from `crates/margin/src/theme.rs`) in `init` and again in `theme-changed`. A guest never returns colours. It returns style ids (`heading`, `code`, `link`, a highlight capture name) and the core maps them with the current theme, so light and dark, the accent colour and the text size setting apply with no extension release.

### Focus and shortcuts

- The core owns focus. A guest never sees a key it did not ask about.
- Margin's window-wide keys (⌘S, ⇧⌘S, ⌘N, ⌘O, ⌘W, ⌘Q, ⌘Y, ⌘1 to ⌘9) are handled by Margin and never reach an extension, as for surface extensions.
- Plain typing goes to the core's text component first. For the contexts the extension names in `contributes.inputContexts` (a typed sign, Enter, Backspace, Tab, paste) the core applies the plain action and sends the guest an `input` call afterwards, as described under "Interface". Everything else is the core's default and needs no call.
- An extension binds its own keys with `contributes.keybindings`, an action id and a keystroke. The core binds them in a key context named after the extension, active only in its tabs, and sends the action to the guest as an `input` call.

### Crash behaviour

- A trap ends that tab's instance. A call that runs past its deadline is interrupted, and the worker opens a new instance from its own copy of the text and answers with that. A second miss in a row ends the instance. Nothing else is affected, because each tab has its own store.
- The text is safe. The core holds it, and the core applied the change that caused the trap before it told the guest. The spike's tests check this for a guest that traps and for one that never returns.
- The tab switches to the core's plain text component on the same text, with a banner "The Markdown editor stopped. Your text is safe." and a Restart button. Typing continues, saving works and the agent keeps its text tools. Restart opens a new instance from the core's text.
- A hang is stopped at the call's deadline. The spike stops a looping guest at its 100 ms deadline, to within a millisecond (see "Measurements"). The deadline runs on the background thread, so a hanging guest never freezes the window, and the epoch stop frees its thread. Two missed deadlines in a row stop the instance.
- A guest that fails to compile or instantiate shows the same banner on first open.

### Packaging in the catalog

- `type: "component"`, platform key `any`, archive `<id>-<version>-any.tar.gz` holding the manifest, the module, grammars, queries and templates.
- Margin compiles on first use, not at install, so one archive serves every Mac. The compile happens once per version and engine.
- The default extensions' archives are also copied into the app (see "Default extensions").
- Size matters. The spike's Markdown guest is 369 KB without Mermaid. With the Mermaid renderer in it the module is 22 MB, and its first compile is slow (see "Measurements"). The Markdown extension therefore ships Mermaid as a separate module that the manifest names under `component.modules`. The core instantiates it lazily, on a background thread, under the 5 s deadline, the first time a diagram needs rendering, and caches the SVG by source and theme. A file without diagrams never pays for it. The core's diagram dialog uses the same module, so the dialog stays in the core and needs no panel description.

### Exporter module

A component or web extension exports its text formats through an exporter module: a WebAssembly component, separate from its editor module, that implements the `exporter` world of `margin:ext`. A text format needs no running editor for this, because the core already holds the whole document. The module turns that text into a file, in a store of its own, so Code (no editor module at all), Markdown and HTML all export the same way. The core's export service (`crates/margin/src/export`) runs it for File > Export, the chat's `export_formats` and `export_document` tools and `margin export`. Surface extensions keep the protocol path.

The world imports `host` and exports `document-export`.

```wit
interface document-export {
    record request { format: string, text: string, name: string, light: string, dark: string }
    record file { bytes: list<u8>, warnings: list<string>, script-hashes: list<string> }
    record page { markup: string, warnings: list<string> }
    variant output { file(file), print(page) }
    export: func(request: request) -> result<output, string>;
}
```

- `format` is an id from the editor's `exports`. `text` is the whole document as the tab holds it when the export starts, unsaved changes included. For the menu the core reads it after the Save panel closes, for the command in the window's handler and for the chat tool through the chat's text buffer. `name` is the file's name, or the tab's name when it is untitled.
- `light` and `dark` are the two themes as JSON, built from the person's settings (accent and text size): `{ "mode": "light", "vars": { ... }, "sizes": { "prose": 14, "code": 14 }, "syntax": { "keyword": "#9b2393", ... } }`. `vars` are the values of the CSS variables the web editors get (`webext::bridge::theme_vars`, without the leading `--margin-`), and `sizes` are in pixels. `syntax` maps each highlight capture name to the colour Margin's highlight theme gives it in that appearance, as `#rrggbb` (or `#rrggbbaa` when not opaque). It lists the 41 names the highlighter knows, such as `keyword`, `string`, `comment`, `number` and `punctuation.bracket`, and leaves out a name the theme does not colour. A name with a dot and no entry takes the colour of the part before the first dot, as the core does. The chat tool takes the themes when the chat opens, so a theme change shows in its exports after the next tab.
- The `file` output has the bytes, the warnings (sentences for the person, shown as they are) and the CSP hashes of the inline scripts of an HTML file, as in the surface protocol. A format whose `mediaType` is `text/html` gets the HTML rule of `PROTOCOL.md`, section 8. The `print` output is a page (`markup`, a whole HTML document, and `warnings`) that the core prints to PDF, as "Printing a page" below describes. The format's `mediaType` must be `application/pdf`. For any other media type the export fails with `export_failed`.
- The error string of `export` becomes `export_failed` with the string as the message. A trap or an out of memory is `export_failed`. A call past the deadline is `timeout`. No file is written, no temporary file is left, and an existing target keeps its bytes.

The `host` interface is what the module asks of the core. The module has no files, network or clock of its own.

- `read(path) -> result<list<u8>, string>` gives the bytes of a file the document refers to. A relative path is relative to the document's folder, and `..` is allowed. An absolute path and a `file://` address work too. The core refuses a web address, a missing file, a directory, a file over 50 MB, a relative path while the document is untitled (the sentence says it has no folder) and every call when the manifest's `permissions` lack `files.read-sibling`. Each refusal is an error sentence the module can show as a warning.
- `figure(lang, source, dark) -> result<string, string>` draws a diagram with a figure module of the module's own extension, the modules in its `component.modules` of the `margin:ext/figure` world. `lang` is a module's name in any case, as a fence's language is in the blocks view. The answer is the module's SVG for `source` with the diagram theme the blocks view uses (`DiagramTheme::from_tokens`, built from the light or the dark tokens with the person's accent, as `dark` says), and the core measures the text of the diagram with the same SVG renderer as the blocks view. The error is a sentence: the module's own message for a source it rejects, "this extension has no figure module named ..." for a `lang` that names none, and a sentence about the time when the render passes 5 seconds. An error ends that call only, and the export goes on. A figure module of another extension is out of reach. The export shares each module's `Figure` with the blocks view, which renders one diagram at a time per module, so an export and an open diagram take turns and neither breaks the other.
- `highlight(lang, code) -> option<list<capture>>` gives the syntax highlighting of `code`. `lang` is a language id, an alias or a file extension of any loaded extension's `contributes.languages`, in any case, resolved as the blocks view resolves a fence. Each `capture` has `start` and `end` in UTF-8 byte offsets of `code` and the capture's `name`. The module looks the colour up in `syntax` of the request's theme for the appearance it draws. A range with no capture is plain text, and captures may nest or touch. The answer is `None` when no loaded extension contributes the language or `code` is empty. A language with no grammar of its own that the core has built in (JSON) works the same way. The core builds one highlighter per language for each export.

The core takes everything these two calls need on the GPUI thread when the export starts, the diagram themes, the SVG renderer and the language list, and runs the calls on the export thread. Nothing in an export runs on the GPUI thread. As with the themes, the chat tool takes them when the chat opens.

#### Printing a page

An exporter that answers `print` needs no PDF engine. The core prints the page with the system web view and writes the PDF the way it writes every export, to a temporary file that it renames onto the target.

- Policy. The core puts the Content-Security-Policy of an HTML export without scripts (`default-src 'none'; img-src data:; style-src 'unsafe-inline'`, and the rest of `PROTOCOL.md`, section 8) into the page's `<head>` before it loads. The page can use inline styles and `data:` images and fonts. A web address, a stylesheet link, a frame or a form reaches nothing.
- No scripts. JavaScript is off in the web view, so the page must be finished markup. A `<script>` never runs. The web view loads the page once, with no base URL, and refuses every other navigation.
- Light. The page prints in the light appearance, whatever the app's appearance is, so a `prefers-color-scheme: dark` rule never applies.
- Paper. The paper is the person's default paper size (`NSPrintInfo.sharedPrintInfo`, A4 or Letter by region), upright, with 18 mm margins on all sides and no header or footer. The content is fit to the page width. There is no option for size, margin or orientation.
- Pages. The web view breaks pages as WebKit prints them. `break-inside: avoid` on a block shorter than a page moves the block to the next page when it would straddle a break. On a table, `break-inside: avoid` on `<tr>` does not keep a row whole in WebKit: the row is cut. Put a block with `break-inside: avoid` in each cell instead, and the row stays whole. Backgrounds print when the element has `print-color-adjust: exact` (with `-webkit-print-color-adjust: exact`), which the tests set on every element that has one.
- Timeout. The page must load and print within the export's deadline (300 seconds, or `--timeout`). A page that does not finish is `timeout`, and the web view is closed.
- Failures. A web view that fails to load the page, or a print the system refuses, is `export_failed`. No file and no temporary file is left behind, and an existing target keeps its bytes.
- Window. The print runs in a window that is never shown, with no print or progress panel, so the app keeps drawing. The export thread waits while the main thread does the AppKit work, so the main thread is never blocked on the export thread.
- Windows. PDF export is not available there yet. A `print` output fails with `export_failed` and the message "PDF export is not available on Windows yet."

Limits. The deadline for `export` is the caller's export timeout (300 seconds by default, `--timeout` for the command). The module's memory is `exporter.memoryMb`, 256 by default and 512 at most. The core compiles the module once per extension version and shares it between tabs, and it creates the store on the export thread, never on the GPUI thread.

## Web type

A web extension is an HTML page, with its scripts and styles, that runs in the system web view. The core owns the web view (`crates/margin/src/webview`, wry over WKWebView on macOS, WebView2 and WebKitGTK later). The core never bundles a browser engine.

### Manifest

`type: "web"`, `web: { "entry": "index.html", "inspector": "inspector.js" }`, file editors or languages, `permissions`. `inspector` is optional: a script the core runs in every frame the page shows, in its own content world (see "User content"). The archive holds the manifest, the page, scripts, styles, assets, grammars and templates. There is no executable.

### Lifecycle

1. A tab opens a web view of its own and loads `margin-ext://<id>/<version>/<entry>`. A custom URL scheme handler serves the files of the extension's folder, read only. There is no `file://` URL, so the page cannot reach any file outside its bundle.
2. The core sends `init` through the bridge with the file name, whether it is read only, the theme and the text (text formats), and waits for `ready` from the page.
3. A tab that is hidden keeps its web view. The core draws a snapshot while a popover covers the view (the snapshot swap the HTML editor already has).
4. Closing the tab destroys the web view. An update restarts the tab's page on the new version from the core's text.
5. Every open web tab costs a web view and WebKit's content process, in memory and in start time. The spike did not measure it. This is why HTML is the only default web extension, and why previews of text and media are component extensions.

### Protocol

JSON messages over the bridge. The page posts with `margin.post(message)` (which calls `__marginPost`, and so `window.webkit.messageHandlers.margin.postMessage`). The core calls `window.__marginReceive(message)` with `evaluateJavaScript`, and the page sets `margin.receive` to take them. A message that arrives before the page set `margin.receive` waits for it. Every message is an object with a `t` field.

| Direction | Message | Meaning |
|---|---|---|
| page → core | `ready` | The page's scripts ran and it can take `init`. The core answers with `init` |
| core → page | `init { file, readOnly, version, text, frameUrl, theme }` | Open this text. `version` counts the text's changes. `frameUrl` is the `margin-user://` URL the page puts in its frame |
| page → core | `mode { mode }` | `"source"` asks to open as text, for an empty page. Ignored once the person chose a mode |
| core → page | `changed { version, changes }` | The core's text changed, whoever changed it (typing in Source, the agent, undo, a `replace` of the page itself). One small change of `{ range, text }`, in byte offsets of the text before it |
| page → core | `replace { base, range, text }` | The page edits. `base` is the text version the range refers to. The core refuses a `base` that is not the current version, and a range outside the text or inside a character, and answers with `rebase`. It applies a good one as one step of the undo history |
| core → page | `rebase { version, text }` | The page's edit was refused. This is the text as it is |
| page → core | `selection { range, label, address, about }` | The selected element's bytes, a label for the chip and an address (a CSS selector) the agent can use to find it again. No range means a selection that is not in the source, for example an element a script made. `about` is the sentence the agent gets about the selection instead of the CSS selector one. A page that sends it may leave out `range`, and the core quotes no source then |
| core → page | `theme { theme }` | Appearance changed. `theme.vars` are the values of the CSS variables, `theme.mode` is `light` or `dark` |
| page → core | `open { url }` | A link was clicked. A local file opens in a tab, `http`, `https` and `mailto` open with the system, and anything else opens nothing |
| page → core | `configure { command }` | A command for the inspector in the user's frame, run as `__marginConfigure(command)` in the inspector's world |
| core → page | `inspect { message }` | What the inspector said, as the JSON string it posted. `{"t":"hello"}` comes at the start of every load of the user's frame, and the page answers with `configure` |
| core → page | `view { mode }` | Which view of the page the tab shows, `"edit"` or `"preview"`. Sent after every `init` and when the person switches. In `preview` the page turns the inspector off with `configure`, clears the selection and ignores the inspector's `select`, `edit`, `editgap` and `delete`. It does not load the frame again. Only an editor with `preview: true` gets it |
| page → core | `failed { message }` | The page cannot go on, for example its editor threw while starting or did not come up in time. The core shows "The page stopped" with Reload, as for a crash, and logs the message |
| page → core | `log { message }` | A line for Margin's log |

The core keeps the text and applies every edit itself. The page keeps a copy that it moves forward with `changed`, and it never sends a whole document back. It debounces its own reloads (120 ms), waits while the person types in the page, and restores the scroll position and the selected element after a load.

A tool of the extension's `tools.json` with `annotations.margin.snapshot: true` (the HTML extension's `render_page`) is served by the core: it returns a PNG of the web view. The agent is offered it only while the page is showing.

### User content

The HTML extension shows a user's own page, which may contain any script. It runs in a frame the extension's page creates, with none of the bridge in it.

- The frame is `<iframe sandbox="allow-scripts">` without `allow-same-origin`, so its origin is opaque. It cannot touch the parent's DOM, storage or cookies, and cross origin rules block `window.parent` access.
- The frame has no `allow-forms`. On macOS the system web view still fires a form's `submit` event, so the page's own submit handlers run, in Preview and in Edit. The navigation that would follow never happens, so a form that relies on sending data to an address or on reloading the page does nothing. Dialogs, pop-ups and new windows stay off.
- The frame loads from a second scheme, `margin-user://<doc>/…`, that serves the document and the files next to it, read only, from the document's folder and nowhere else. The page's `fetch('file:///etc/passwd')` fails, because `file:` is not loadable from an opaque origin and the scheme serves nothing outside the folder.
- The page world's bridge accepts a message only from the main frame whose origin is `margin-ext://<id>`. A message from any other frame is dropped (and logged), so `webkit.messageHandlers.margin.postMessage` called from the sandboxed frame does nothing, although the handler object exists there. The script that defines `__marginPost` is injected into the main frame only, so it does not exist in the user's frame.
- The inspector (hover and click to select an element, edit in place, delete) is a script injected into every frame in its own content world (`WKContentWorld`) with a handler of its own. That handler accepts a message only from a frame at `margin-user://<id>`, and the core hands it to the page as `inspect`. The script does nothing unless its frame is at that scheme. Scripts of the user's page run in the page world and cannot see the inspector's world.
- The navigation delegate refuses every navigation of the main frame except the loads Margin started, and every frame navigation except to `margin-user://` and `about:blank`. A click on a link becomes `open`.
- Scenario S7 checks this with a fixture page that tries `window.parent`, `webkit.messageHandlers`, `__marginPost`, `fetch('file:///etc/passwd')` and navigation.

### Permissions

- The page loads only its own bundle. The core sets a content security policy on it, `default-src margin-ext: ; connect-src margin-ext: ; frame-src margin-user:`. The page can read its own bundle with `fetch` and XMLHttpRequest, and it has no network: `connect-src` names neither `margin-user:` nor `http` and `https`.
- It has no file access except through the bridge, and the bridge offers text and `open` only.
- A capability beyond that is declared in `permissions` and shown before install, as for the other types.

### Versioning

`marginApi` as for the component type, and `web: { "bridge": 1 }` names the generation of the message set above. A message that Margin does not know is ignored, and a page that needs a newer bridge is not loaded. The page can ask for a feature with a `capabilities` field in `ready`.

### How it reaches the chat agent and history

As for text formats. The core holds the text. The page edits with `replace`, every edit goes through the core's text (undo, history, the agent's tools and the selection chip stay the same). The HTML extension's own tools, `render_page` and the inspector's element selection, are declared in `tools.json` and called through `tool`.

### Theme

The theme is sent as CSS variables set on the page's root (`--margin-bg-editor`, `--margin-text`, and the rest of `theme.rs`'s tokens) in `init` and `theme`, so the page follows light and dark without code. The user's own page inside the frame keeps its own styles.

### Focus and shortcuts

The web view takes the keyboard when it has focus. Margin's window-wide keys are handled by Margin first, as for surface extensions (`margin_owns`). Popovers that cover the view use the snapshot swap, because a native web view draws above GPUI content otherwise.

### Crash behaviour

- WebKit's content process can die. The navigation delegate gets `webViewWebContentProcessDidTerminate`, and the tab switches to Source (the text component on the same text) with a banner "The page stopped. Your text is safe." and a Reload button. Only that tab is affected.
- The core holds the text and applied every edit before the page heard about it, so nothing typed or saved is lost. Reload loads the page again from the core's text and shows it.
- A page that does not send `ready` within 5 s shows the same banner. The core does not wait on the page for any edit.
- A page that sent `ready` and then cannot go on, because its editor threw while starting or did not come up within 10 s of visible time, sends `failed { message }`. The core shows the same banner and logs the message. An older Margin logs the message as not understood and shows the page as it is.

### Packaging in the catalog

`type: "web"`, platform key `any`, archive `<id>-<version>-any.tar.gz` holding the manifest, page and assets. The HTML extension is bundled. Its HTML, CSS and JavaScript grammars join it in step 3 of phase B.

## Surface type

Surface extensions are what exist today. They run in their own process and draw into IOSurfaces that the core shows. `PROTOCOL.md` is the specification, and the points below say where each item is in it.

- Manifest. `PROTOCOL.md`, "Manifest". `type: "surface"` is the default when the field is missing.
- Lifecycle. `PROTOCOL.md`, section 1 and "Catalog": one process per editor type, serving every tab, started on first use, ended after the last document closes and saves.
- Protocol. `PROTOCOL.md`, "What is built" and sections 1, 2 and 7: control channel, frames and input, file panels and drops.
- Permissions. `PROTOCOL.md`, "Requirements for every editor", item 4: the editor reads only its bundle, makes no network connection, and gets file bytes only through the protocol.
- Versioning. `marginApi` (1) in the manifest and the capabilities the editor declares in `hello`.
- Agent and history. `PROTOCOL.md`, sections 3 and 4: the editor's own MCP tools, filtered by `tools.json` annotations, `requestSave` after each agent turn, marks and `revertTo` when the editor supports `history`.
- Theme. `PROTOCOL.md`, section 6 and `theme { mode }`.
- Focus and shortcuts. `PROTOCOL.md`, "One file per tab": Margin's window-wide keys never reach the editor.
- Crash behaviour. A process that ends shows the tab's install card or a restart banner, and Margin keeps its own copy of the file's bytes before each agent turn (the history snapshots), so the saved file is the last save and the history has the rest. Open question 4 in `PROTOCOL.md` (one process per type, or one per tab) stays open and is not part of this work.
- Packaging. `PROTOCOL.md`, "Catalog": one archive per platform key (`macos-arm64`), with the executable in it. Surface extensions stay optional and are not bundled.

## Core media elements

Media preview becomes a component extension that draws controls for elements the core owns. The core decodes, draws frames, plays sound and applies zoom and pan gestures. The extension decides what controls exist and where. No frame, sample or decoder object passes through WebAssembly, and the interface names no operating system type.

### Why this shape

The earlier idea was a web extension, using `<img>`, `<video>` and `<audio>`. That would depend on what the system web view decodes, and the preview today uses native decoding for formats such as HEIC, TIFF, FLAC and CAF. With core elements the formats are the core's, as they are today, and the extension still owns the layout and the controls. The spike built this on the real `MediaPreview` element (see "Measurements").

### Which files open in the preview

The core holds no list of media types and no table of first bytes. The Media extension's `contributes.fileTypes` gives each type its `media` kind and its `magic` rule, and the types macOS cannot play (mkv, avi, wmv and others) carry `noEditorDetail` (see "File types"). WebM and Ogg types open in the preview on every platform, and where the back end cannot play them the preview shows the no-editor card. The editor registry treats the media editor like any other editor, and it comes last for its types: an editor of another extension that opens the same type wins. With no media extension loaded, a `.png` opens in no preview.

### An editor with a preview

A surface editor can declare `"preview": true`. For a file whose type has a `media` kind in `contributes.fileTypes`, its tab then has Preview and Edit in the tab bar switch, drawn like the HTML tab's, with no Source. The tab opens in Preview, and the core's media element draws the file, so no process of the extension starts. A type of the editor with no `media` kind opens in Edit and has no switch.

A surface editor of very large files, such as a video editor, also declares `"opensPath": true`. A file of a type it opens but does not write then opens by path: the core sends `init` with `file.path` and no bytes, never reads or copies the file, and saves what the editor sends to a project file next to it. `PROTOCOL.md`, "Manifest", has the rules.

- Edit starts the editor in the same tab, on the same file, with the same chat. The tab keeps one view and one link to the editor for its whole life, so the chat's tools, exports and history follow the editor when it starts.
- Preview, from a running editor, asks it to `encode` the document and shows those bytes, so unsaved changes show. The editor keeps its process and document, hidden, and Edit shows it again at once.
- A call of the agent to one of the editor's tools switches the tab to Edit first. An export (File > Export, the chat's export tool, `margin export`) starts the editor behind the Preview and leaves the tab in Preview.
- A change of the file on disk reloads the Preview, as it does for a media tab. Save, Close and Rename act as they do for a media tab while the editor has not started, and as for a surface tab once it has.
- The mode is not remembered: a file with a Preview always opens in Preview, except one restored from unsaved changes, which opens in Edit.

The extension does nothing for Preview. It needs `preview: true`, a `media` kind for each type the picture can stand for, and an editor whose `encode` answers with a file the media element can decode. The media element decodes unsaved bytes of every image type it shows. GPUI reads PNG, WebP, TIFF and SVG directly. A type that needs the system's image conversion (JPEG, for its orientation tag) goes through it from memory: ImageIO on macOS and WIC on Windows, and on Linux GPUI's own JPEG decoder. HEIC has no unsaved-bytes decode on Linux. Video is not decoded from bytes: its preview plays the file on disk.

### Elements

| Element | Shows | The core applies itself |
|---|---|---|
| Image | A decoded picture at a zoom, fitted by default, with a checkerboard under transparency | ⌘-scroll and pinch zoom about the pointer, scroll and drag pan, click toggles fit and 100% at the point |
| Video | The current frame, fitted with its aspect ratio kept | Click toggles playback |
| Audio | The audio card, no frames | Nothing extra |

### Commands

The extension sends commands. The core applies them in order.

| Command | Meaning |
|---|---|
| `play`, `pause`, `stop` | Playback. `stop` pauses and returns to the start |
| `seek(seconds)` | Jump. The core shows the first frame at the new position and then continues if playing |
| `toggle-mute` | Sound on or off |
| `zoom-in`, `zoom-out`, `zoom-fit`, `zoom-actual` | Image zoom about the centre |

### State

The core tells the extension its state in a `state` record. It names no platform type. The fields are the kind, the status (loading, ready or failed with a message), whether it is playing or muted, the position and duration in seconds, the zoom as a fraction and whether the image fits the stage, the natural size in pixels, the width in points of the bar the controls fill, the file size and the file's type. A guest with a status that is not ready draws disabled controls. The core draws its own card for a file it cannot decode.

### Layout

The guest answers `layout(state)` with the controls, a `bar-height` and `max-hz`. A control has an id, a rect in points inside the bar (the bar is `state.width` wide), a widget and an `enabled` flag. The widgets are a button (an icon from play, pause, volume and volume-off, drawn as `fill`, `accent` or `quiet`), a slider (value and maximum), a label (text, a tone of secondary, mono, chip or key, and an alignment) and a rule. The core draws them with its own tokens and fonts, so the extension picks no colour. The video bar is a 44 point row and a 28 point footer, the image bar is the footer, and the audio bar sits inside the core's audio card. The extension's `margin-extension.json` claims the same file types as the core's decoders. A core test compares the two lists.

If the guest traps or misses its deadline twice, the bar shows "The controls stopped. Your file is safe." with a Restart button. The element, its keys and its gestures keep working, because the core owns them.

### Throttling

- The extension gives `max-hz` in its layout, the most state updates per second it wants while playing. The shipped guest asks for 4.
- The core sends a state update when something the guest shows changed and at most `max-hz` times a second. A change inside the interval is sent when the interval ends, so the guest always hears the last state and a state never sits unsent.
- A command's result is sent at once, inside no interval, so a button the person pressed shows its new state in the next frame.
- A press on the extension's control costs one guest call. The measured cost is in "Measurements".

### Gestures

The core applies gestures itself, the moment they arrive, and tells the extension afterwards. A pinch or ⌘-scroll changes the zoom inside the event handler. The guest hears the new zoom at the next throttled update and redraws its label. A host test in the spike (`tests/media_gesture.rs`) checks the order: the zoom has changed and the guest has not been called when the gesture handler returns, and the guest hears it after.

A drag on the extension's seek bar is a gesture on a control. The core moves the thumb at once and keeps the newest position under the pointer. The frame that draws it hands one `press(control, value)` to the worker, so a drag sends at most one press for each frame whatever the pointer rate. The press is a message to the worker thread and is never a guest call in the mouse handler. The answer's commands apply whatever the version, because a press is the person's act. Only the layout in an answer is dropped when a newer state was sent since.

### Keyboard

The core binds the preview's keys (space toggles playback, `=`, `-`, `0` and `1` zoom) in the media key context, as it does today. They are the same commands as the extension's buttons.

### The agent

A media extension offers the agent no editor tools, as the preview does today (`crates/margin/src/preview/agent.rs`). The agent reads and changes the file on disk with its own tools. A later extension could add a tool such as `render_page` to a component or web media viewer, and the core has no way yet to snapshot a media element for the agent (not built, and not needed for the move).

### How another platform adds a decoder

The element is a core type with a decoding back end behind it. Today the back end is AVFoundation for audio and video (`preview/av.rs`) and ImageIO plus the `image` crate for pictures (`preview/image.rs`). A platform without them adds a back end that implements the same small interface: open a file, report duration and natural size, play, pause, seek, mute, deliver the current frame, deliver a decoded picture. Windows would use Media Foundation and WIC, and Linux GStreamer and the `image` crate. The extension is unchanged, because it only sees state and commands. A format a platform cannot decode shows the core's "Open with default app" card, as an unplayable file does today. The extension's `selector` lists the types it claims, and the core drops those the platform's back end does not decode.

## Measurements

The spike is `spikes/component/`. Its `README.md` has the method, every table and the raw numbers. The machine is an Apple M6 with 32 GB, release builds, a real window on a 60 Hz display, so a frame ends on a 16.7 ms boundary. "Handler" is the time spent inside the key event. "Key to frame" is the keystroke to the end of the first frame drawn after it, which is what a person feels.

The media numbers below were measured again with the shipped guest and the core's bar (spike README, "A4 with the shipped guest"): 14.1 percent of a core while playing against 11.7 built in, 3.97 state updates a second, seeks to a new frame in 25 to 45 ms (about one frame more than the spike's direct call), and 20 of 20 zoom gestures applied before the guest was asked.

### What was measured

| Measure | Native (today) | Guest or wasm path |
|---|---|---|
| Markdown, 1 MB, 600 keys, handler p50 / p95 / max (the spike calls the guest inside the handler, the design does not) | 10.1 / 12.3 / 39.4 ms | 2.5 / 5.1 / 8.7 ms with the call and the splice both in the handler |
| Markdown, key to frame p50 / p95 / max (spike path, guest in the handler) | 12.0 / 15.9 / 22.1 ms | 11.6 / 21.2 / 26.4 ms |
| Markdown, guest call and conversion p50 / p95 / max (the cost that moves off the key path) | not applicable | 0.17 / 0.33 / 0.47 ms |
| Markdown, applying the splice to the core's document p50 / p95 / max | not applicable | 0.62 / 1.44 / 1.69 ms |
| Markdown, frame CPU p50 / p95 | 0.7 / 1.6 ms | 2.3 / 7.0 ms |
| Markdown, scroll frame CPU p50 / p95 | 1.7 / 2.6 ms | 1.2 / 1.9 ms |
| Markdown, resident memory open / after typing | 183 / 561 MB | 197 / 269 MB |
| Markdown, open (compile or load, first parse) | 15 ms build | 17.7 ms cached, 60.8 ms cold compile |
| Code, 444 KB Rust, 500 keys, handler p50 / p95 | 1.15 / 5.4 ms | 1.30 / 2.7 ms |
| Code, key to frame p50 / p95 / max | 12.0 / 13.4 / 18.0 ms | 11.9 / 14.3 / 33.4 ms |
| Code, 8,000 lines, key to frame p50 / p95 | 11.6 / 15.0 ms | 10.8 / 13.6 ms |
| tree-sitter incremental parse p50 / p95 | 0.52 / 0.59 ms | 0.53 / 0.60 ms |
| Grammar load (1.1 MB `.wasm`) | not applicable | 12.6 to 18.6 ms, once per language |
| Mermaid render of a 5 node diagram | 0.03 to 0.06 ms | 0.05 to 0.08 ms, same SVG bytes |
| Mermaid guest, size, cold compile, cached load | not applicable | 22.4 MB, 1,370 ms, 3.4 ms |
| Binary size with and without `wasm` | 69.6 MB | 98.5 MB (28.9 MB more) |
| Binary size, `margin` release (2026-12-23, one wasmtime 48) | 73.84 MB with wasmtime 52 and 48 | 64.68 MB, 9.16 MB smaller |

### Findings

- Native Markdown typing is slower than the guest path today. The core parses all 1 MB on every key (10 ms), and its memory grows about 4 MB a key. A guest that reparses a window and returns a splice takes 2.5 ms. The frame itself still ends on the next refresh, so a person sees the same latency.
- The spike ran the guest inside the key handler, to learn what a call costs. The design does not. The core applies each edit and draws it, and the guest answer lands later (see "Interface"). A call is 0.2 ms and the splice 0.6 ms at p50, so a late answer is about one frame behind. The spike's p95 of key to frame is 5 ms worse than native because the core resets its list state after a splice. With the design that cost leaves the key frame and falls on the frame the answer lands in. The new design's key to frame was not measured, and the 25 ms limit rests on the core drawing the keystroke itself, as it does today (p95 15.9 ms). Phase B measures it before the Markdown move counts as done.
- A wasm grammar costs nothing per key. Only the lexer and external scanner run in the module. The same highlight code runs for both.
- Highlighting above 256 KB lags in the core's highlighter, for native and wasm grammars alike. gpui-component edits the tree on each key and reparses in the background after 150 ms, so new text has no colour until then.
- Two things cost real size. wasmtime adds 28.9 MB to the binary in the spike, which then linked two copies (52 for components, 48 through tree-sitter's `wasm` feature). The core now pins wasmtime 48 to match tree-sitter, so it links one copy and the `margin` release binary is 9.16 MB smaller. tree-sitter's `wasm` feature still needs `cmake` to build. The Mermaid renderer makes a guest of 22.4 MB with a 1.4 s cold compile, so it must be a separate module that loads on the first diagram.
- Epoch deadlines work. A looping guest is stopped at its 100 ms deadline and a trapping guest leaves the core's text intact (see the tests in the README).

### Limits for scenario S4

S4 passes when, in a release build on a machine like the one above, these hold for a Markdown file of 1 MB and a code file of 450 KB. They are set from the measured p95 and max with a margin of at least 1.2, and they apply to the default extensions with their guests. The key to frame limit is 25 ms, one refresh and a half, because the core draws the keystroke itself.

| Measure | Limit |
|---|---|
| Key handler, p95 | 8 ms |
| Key to frame, p95 | 25 ms |
| Key to frame, max over 500 keys | 60 ms |
| Frame CPU while typing, p95 | 10 ms |
| Scroll, frame interval p50 | 17 ms, and frame CPU p95 of 8 ms |
| Guest answer for the current version, p95 (from the change to a splice ready, off the key path) | 5 ms. The deadline of 100 ms is the hard stop, and a stale answer is dropped, not applied |
| Open to first frame, cached | 150 ms |
| First open after install or update, with a cold compile | 400 ms, and 3 s for a Mermaid module |
| Resident growth over 600 keystrokes in 1 MB | 150 MB |
| Colour for typed text in a code file over 256 KB | within 400 ms of the last key |

The harness reports every one of these as JSON. The S4 check in phase B is a run of it on the shipped guests with this table as thresholds. The limits for a guest on a file with Mermaid diagrams are the same, because the diagram renders on a background thread and does not enter the key handler.

### S4 as measured on the shipped extensions

Release build, 1 MB Markdown file with 47 Mermaid fences, 600 keys, a real window in an Aqua session. The first-open rows use the Markdown module alone, because the diagrams draw afterwards on their own threads.

| Measure | Limit | Result |
|---|---|---|
| Key handler, p95 | 8 ms | 3.8 ms |
| Key to frame, p95 / max | 25 / 60 ms | 21.7 / 25.4 ms |
| Frame CPU while typing, p95 | 10 ms | 6.8 ms |
| Scroll, frame interval p50 / frame CPU p95 | 17 / 8 ms | 16.7 / 2.6 ms |
| Guest answer after the handler, p95 | 5 ms | 3.0 ms |
| Open, cached | 150 ms | 39 ms (35 to 39 over runs) |
| First open, cold compile of `markdown.wasm` (1 MB) | 400 ms | 62 to 80 ms compile, 25 ms for the 1 MB parse, about 95 ms in all |
| Mermaid module cold compile (22 MB) | 3 s | 1.4 s |
| Resident growth over 600 keys | 150 MB | none measured |
| Colour of typed text in a code file | 400 ms | in the same frame, since the incremental parse takes 0.6 ms |

### Memory of a document with diagrams

The 940 MB that this section used to quote came from `s4_key_path`, which holds three views of the diagram file in one process, so three of everything, and compiles the 22 MB Mermaid module cold. It is RSS in a test process, not what one tab of the app holds. The real app, one tab, measured as phys_footprint (`footprint -p`) with `scripts/diagram-memory.py`, on a release build with the compiled module cache warm (the second launch of a version on):

| Measure (MB over the same text with the diagrams as plain code) | Before | After |
|---|---|---|
| 47 distinct diagrams, scrolled to the bottom and back | 284 to 293 | 81 to 92 |
| 3 distinct diagrams (the 1 MB `large.md`), same scroll | 21 to 23 | 8 |
| Same, 10 theme switches, after 2 and after 10 | 292 and 292 | 94 and 94 |
| One diagram edited 50 times, after edit 10 and after edit 50 | 260 and 444 (total) | 235 and 238 (total) |
| 47 diagrams, tab closed and 5 s idle: diagram memory just before the close, then after it | 292, then not measured | 94, then 5 |

**Limit L: diagram memory stays under 150 MB for a document of 47 distinct diagrams, and under 30 MB for one with a few.** It is measured as above. Beyond that, `RASTER_CAP` bounds the pixels: a view keeps at most 32 MB of diagram rasters in memory, plus whatever the last two frames drew.

What holds the rest:

- The cache keeps each diagram's SVG by source and theme (at most 64 entries, some kilobytes each). Pixels live in a second cache keyed by source, theme and pixel width, with a cap in bytes. A raster is as wide as the block shows it times the window's scale factor, rounded up to 32 pixels, so it is never blurrier than the screen. It is drawn off the main thread, and the block keeps its height from the SVG's size while that runs.
- GPUI keeps a GPU texture page for every raster it painted. About 55 MB of IOAccelerator memory stays once the 47 diagrams have been on screen, and GPUI frees it only as pages empty. That is the largest part of what remains, and this repo does not patch GPUI.
- The first diagram of a Margin version compiles the Mermaid module. On a fresh install the process then holds about 400 MB the compile freed and the allocator kept, with no cache or diagram holding it. It falls later, at a time the app does not control, and `malloc_zone_pressure_relief` after a render did not bring it back sooner in the runs here. The compile runs in `component/`, which this change leaves alone. The compiled module is cached on disk, so later launches do not pay it.
- `Runtime::load` caches the compiled module on disk, so each `Figure` loads its own copy. Tabs now share one `Figure` per extension, version and module path (`shared_figure` in `view/link.rs`, held by `Weak`), so a second tab does not load the module again. This was not measured with several tabs open.
- After each render and raster, and when a view drops, the app calls `malloc_zone_pressure_relief` (`diagram::release_freed_memory_soon`). The runs do not separate its effect from the smaller rasters, so no figure is claimed for it.

Key to frame on the 1 MB files in `s4_key_path` (release, no display): p95 9.5 ms with 3 distinct diagrams and 19.7 ms with 47 distinct diagrams, under the 25 ms limit. Scroll frame CPU in the real window (`scrollcpu` capture step, 1,500 scroll events of 40 points through the first diagrams, the time of `Window::draw`): p95 3.1 ms with 3 distinct diagrams and 2.3 ms with 47, under the 8 ms limit.

A test that waits for every diagram task, such as `s4_first_open` on this file, reads 1.4 s because it includes the Mermaid compile and the rendering, which the app does after the first frame.


## Markdown on the component type (feature map)

### What the core does and what the guest does

The core's `BlocksView` keeps drawing blocks and editing fields in place. The guest takes over what is Markdown: the parse of a change into blocks, and the rendering of Mermaid. The verdict from the spike is that the component type is fast enough for Markdown, and that it fits the parse and diagram parts well. It does not yet cover the interactive features, which need an `input` call and popover and panel descriptions. The spike did not build them. Nothing here needs a private shortcut. Each gap becomes a general capability in the list under "General capabilities the moves add".

| Feature today | Interface pieces it uses | Status |
|---|---|---|
| T11 blocks edited in place | `blocks` resource: `parse`, `edit` returning a splice. The core's blocks view draws the fields and holds the selection. A field edit is a change `{ range, text }` applied to the core's text, then `edit` | Proven for the parse and splice path (equal to `Doc::parse` for 600 keys and the unit test). Editing a field through the extension's own input is not exercised |
| T17 Mermaid | `mermaid(source, dark)` returns SVG. The core draws it in a figure element | Proven for the render, with the SVG equal to the native one. The figure element with pan and zoom is the core's existing one and is not driven by the guest yet. The module must be separate |
| T19 table rows and columns | `input(action, selection)` returns a list of changes. The table bars are a popover description | Designed, unproven. Row and column edits are text rewrites of the table block, so the answer is a change list the core applies like any edit |
| Paste | `input(paste, selection, text)` returns changes. The core already gets the clipboard text and, for images, the bytes with `files.read-sibling` for the write | Designed, unproven. Pasting an image needs the core to save the file and ask the guest for the link text |
| Slash menu | `input(typed "/")` returns a popover description, a list of items with ids. The core draws it at the caret and sends the chosen id back to `input` | Designed, unproven. Needs the popover description and a caret position from the core |
| Diagram dialog | A modal with a source editor and a live diagram | Does not fit as written. A dialog is a tree of controls around a text editing component and a figure element. The component type returns small trees for menus, panels and controls (the media guest proves that), but nothing yet lets a guest name a text editing component or a figure inside one. The proposal is a general `panel` description that can contain a text component bound to a range of the core's text and a figure bound to a `mermaid` call. Until the core has it the dialog stays a core feature that calls the Mermaid module, which is accepted. |

What fits poorly is the dialog only. The other five fit with the three additions, `input`, popover descriptions and panels, and they use the call and deadline rules that the spike measured. If those additions were rejected, the fallback is a web extension for Markdown, with its own editor in the web view, but that gives up the native feel and costs a web view per tab. That is why this document does not recommend it.


## Markdown as built

The Markdown extension (`extensions/markdown`) is a component extension of the `blocks-editor` world. Its block model lives in the shared crate `crates/margin-blocks`, which both the core and the extension build by path. The crate has no Markdown parsing. It holds the document, block, field and span types, the splice and patch operations, and the text helpers the core needs to draw and move a caret.

### What runs where

- The extension parses Markdown into blocks (pulldown-cmark), and holds every rule for editing a block in place: Enter, Backspace, Delete, Tab, wrapping, task toggles, moving a block, the table operations, paste (HTML to Markdown with html5ever), the slash menu items and what each does.
- The core keeps the text and the undo history. It draws the blocks, holds the selection, and handles the mouse. It never calls the guest on the main thread.
- One worker thread per tab owns the instance. A key becomes an `input` call that the worker answers later.

### The key path

1. The person types. The core applies a default edit at once: the typed text replaces the selection, a Backspace or Delete in a field removes one grapheme, a paste without HTML inserts the plain text. It patches its own blocks without parsing (a character never changes the block count), draws, and sends the worker an `input` with the action, the default it applied, and the selection before and after.
2. The guest runs its rules on the document as it was before the default. It answers with a splice (the blocks for the new text) and an outcome: one edit as a diff against the text after the default, a caret, a popover, and an undo hint.
3. An action with no default (Enter, Tab, wrap, toggle task, move block, table operations, insert after, choose, delete word, paste with HTML or an image) waits for its answer. Later keys wait behind it, in order, so a fast typist never sees a key applied before the Enter before it.
4. The core applies the outcome only if the text version is still the one the answer is for. A splice always applies, rebased over what was typed since by shifting block ranges, because it only describes blocks. Typed characters in the manifest's `component.breaks` (for example `*`, `` ` ``, `)`) close the typing undo step before they apply, so an inline conversion made after them undoes alone.

When a splice does not fit the core's blocks (its first block is past the end), the core opens a new guest instance from its own text. The text is never touched.

### Popovers, the dialog and images

- The slash menu is a popover description: an anchor offset and items with an id, label, hint, icon, keywords and a flag for items that need an image. The core filters the items as the person types, and sends the chosen id back as `choose`. The image item opens the Open panel first, then sends the file with the choice.
- A pasted image is written by the core next to the document as `image-<id>.<ext>`, and the guest gets the relative path to link.
- The table bars and the row and column shortcuts are the core's controls. Each sends a `table` action that the guest turns into one text change, so each is one undo step.
- The diagram dialog stays in the core. It draws from the same `figure` module as the block does.
- A fenced block draws as a figure when its language is the name of one of the extension's `component.modules` of the `margin:ext/figure` world (`mermaid` in this manifest), in any case. A fence naming a module the extension does not have shows as code. The core holds no module name.

### Mermaid

`mermaid.wasm` is a second module of the extension (about 22 MB, `component.modules.mermaid`). The core loads it the first time a diagram needs drawing, on a background thread, with its own store for each render and a deadline of 5 s. The renderer measures every label with `metrics.measure`, which calls the core's text measuring, so boxes fit the text as the core draws it. The core sends the theme as JSON (hex colours and font stacks). The core keeps the list of supported diagram types, to show "not supported" without loading the module.

### Mermaid files

A second editor of the manifest, `markdown.mermaid`, opens `.mmd` and `.mermaid` files with `"figure": "mermaid"`: the core's text editor shows the diagram the same module draws for a fenced block, with Rendered and Source buttons and the same zoom and pan as the diagram dialog. The diagram opens fitted to the tab and centred, as in the dialog, and panning or zooming always leaves part of it on the canvas. The diagram redraws 300 ms after the text stops changing, and when the theme changes. A source the module cannot draw shows its message above the source text, and the file is never written on open. Without a `figure` module the editor would register as a blocks editor, because every editor of the extension carries the extension's `component`; the registry checks `figure` first. Source shows as plain text.

### Exports

`export.wasm` is a third module of the extension (about 0.5 MB, the `exporter` of the manifest), built from the same crate with the `export` feature. It gives the editor two formats, "Web page" (`html`) and "PDF" (`pdf`), so File > Export, the chat tools and `margin export` list them with no code of their own. The module renders the blocks that `parse.rs` makes, the blocks the view draws, and so raw HTML stays text and no `<script>` element comes out of the content. Headings, task boxes, quote bars, list indents, code blocks and tables use the sizes and spacing of the blocks view, and the colours come from the request's `light` theme, with the `dark` one under `prefers-color-scheme` for the web page. Fenced code goes through `highlight`. A `mermaid` fence goes through `figure` and becomes a `<picture>` of two `data:` SVGs. A local image becomes a `data:` image through `read`, which needs `files.read-sibling`. A missing image, an image on the web and a diagram that cannot be drawn show their alt text or source and add a warning. Headings get GitHub-style ids, so a link such as `#a-table` works. The PDF is the same page in the light theme only, with `break-inside: avoid` on images, diagrams and table rows, and `break-after: avoid` on headings. A table is rows of fixed-width flex blocks with widths from the longest cell text (0.7 em a character plus 24 pixels, between 60 and 320, a little wider than the view's so a word does not break), not a `<table>`, because WebKit cuts a `<tr>` and a block in each cell at a page break, and also a block inside an inline block or a scroll container. A link colour that is not the default blue uses the accent itself.

### Differences from the built-in editor

- The sign and space that make a block (`# `, `- `, `[ ] `) and an inline closer (the last `*` of `**bold**`) are one undo step of their own, as before. The step boundary now comes from the answer, so a fast typist can get the two typing runs merged when the answer arrives after the next key. The text is the same.
- A character typed on the empty last line of a document before the answer of the first character arrives starts the block without the blank line the answer would have added. This needs two keys inside one answer time, a few milliseconds.
- The table column alignment menu shows the default Left as checked.
- Without the extension a `.md` file opens as source.

### Code exports

The Code extension has one module, `export.wasm`, built by `extensions/code/build.sh` from the crate `code-guest`. Its editor lists two formats, "Web page" (`html`) and "PDF" (`pdf`), for every file the selector covers. The module picks the language from the request's `name` by the `selector` of each entry in the embedded manifest (an exact name such as `Cargo.lock` or `.bashrc`, or `*.ext` in any case; the first match wins, else the file's own extension), then asks the host's `highlight` for the captures and colours each range with the `syntax` map of the request's theme, falling back from a dotted name to its prefix. A file with no grammar (`.js`) has numbered lines and no colours. The page uses `bg-editor`, `text`, `mono-font` and `sizes.code`, and the light and dark colours of the request through `prefers-color-scheme`. Line numbers are CSS generated content (a counter in `::before`) in `text-2`, right-aligned in at least three digits, with 24px (the gutter's 6px gap and the 18px fold lane) before the code, as the editor draws them, so selecting and copying the code gives the source with no numbers, and the numbering is the editor's: one number for each line feed, so a file that ends in a line feed shows a last empty line. In the web page each line is an inline span and a long line scrolls inside the code box. In the PDF each line is a block that wraps (`pre-wrap`, `overflow-wrap:anywhere`) and continuation lines start at the code column with no number. The module reads no files and the page loads nothing from the network.

## HTML exports

The HTML extension (a web type extension with an exporter module) gives its editor two formats, "Web page" (`html`) and "PDF" (`pdf`). `export.wasm` is built from `extensions/html` (package `html-export`) and needs `files.read-sibling`. It rewrites the page in one streaming pass with `lol_html`, which keeps every byte it does not touch, so the page looks the same.

### What is inlined

- Local files become `data:` addresses. The places are `<img src/srcset>`, `<source src/srcset>`, `<video src/poster>`, `<audio src>`, `<track src>`, `<input type=image>`, `<link rel~=icon>` and SVG `<image href/xlink:href>`. The media type comes from the file extension.
- A `<link rel=stylesheet>` becomes a `<style>` that keeps `media`, `id` and `title`. In stylesheets, `<style>` elements and `style` attributes, each `url(...)` becomes a `data:` address, resolved against the folder of the CSS file it is in. An `@import` is inlined in place (inside `@media` when it has a media list), up to 8 levels deep, with a check for cycles. `@charset` is dropped.
- In a `srcset`, each candidate becomes a `data:` address and keeps its descriptor. Chrome may pick a different `srcset` candidate among `data:` URLs than among files, so a `srcset` whose candidates are not to scale can render at a different size.
- A path loses its `?query` and `#fragment`, is percent-decoded, and may be a `file://` address. `data:` and `blob:` addresses are left alone. Attribute values are decoded (`&amp;` and the other character references) before they are used as paths or as handler code.

### Scripts and handlers

- A `<script src>` of a local file becomes an inline script, and `src`, `integrity` and `crossorigin` go. A classic `defer` script moves to the end of `<body>`, in its original order among the deferred ones. An `async` script stays in place. A `type=module` script stays a module.
- Inline text is written with line ends as `\n`, because the browser hashes it that way. In inlined files `</script` becomes `<\/script` and `<!--` becomes `<\!--`. The `file` output lists the `sha256-` hash of every inline script, the page's own, the inlined ones and the generated one below, for the core's policy.
- Each `on*` attribute is removed and its element gets `data-margin-on="<n>"`. One generated classic script before `</body>` (or at the end of the page) assigns `el.on<event> = function (event) { with (document) { with (this.form || {}) { with (this) { ... } } } }` for each one, so `return false` and `<body onload>` work. The moved deferred scripts follow it.
- The page's own Content-Security-Policy `<meta>` is removed, since the core's policy replaces it.

### Warnings

One sentence each, once for each distinct target, in document order:

- An address on the web (`http:`, `https:` or `//`) in any place above, in an `<iframe>`, `<embed>` or `<object>`. The markup stays and the export does not load it. A plain `<a href>` or `<form action>` is a link and gets no warning.
- A local file that `read` refused or could not find (the core's sentence is in the warning), a local page in an `<iframe>`, `<object>` or `<embed>`, a link to a local file, a `javascript:` link, a `<base>` element, and a module script that imports a local file. Each stays as it was.

### PDF

The `pdf` format runs the same pass without scripts: every `<script>` and `on*` attribute is removed, `<noscript>` stays, and `<style>*{-webkit-print-color-adjust:exact!important;print-color-adjust:exact!important}</style>` goes at the end of `<head>`, so backgrounds and colours print. A page that had scripts gets one warning that they do not run in the PDF. The output is `print`, and the core prints it in light with JavaScript off.

The core adds the HTML policy and, when the page has no viewport `<meta>`, `width=device-width,initial-scale=1` to the "Web page" bytes. The exporter writes neither.

## Excalidraw as built

The Excalidraw extension (`extensions/excalidraw`, a web type extension, version 0.1.0) opens `*.excalidraw` files in Excalidraw's own editor. It comes from the catalog and is not bundled in `Margin.app`.

### What runs where

`build.sh` bundles `@excalidraw/excalidraw` 0.18.1, React 19 and the page's code (`page/main.jsx`) with esbuild into `dist/`, and copies Excalidraw's fonts into `dist/fonts/` without Xiaolai, the 12 MB Chinese and Japanese handwriting font. `asset-path.js`, a classic script that runs first, sets `EXCALIDRAW_ASSET_PATH` to the page's `dist/` folder, so the fonts load from the bundle. The CDN addresses in Excalidraw's font rules are refused by the content security policy and the local files are used. The editor has `text: true` and no `preview`, so the tab has Rendered and Source buttons and View, Show Excalidraw Source (⌥⌘U).

### How a hand edit becomes one `replace`

`page/model.js` (no DOM, tested under node) holds the text and its version. `page/scan.js` scans the JSON and records the byte range of every element in `elements` and of every entry in `files`. The model keeps `synced`, the version and `versionNonce` of each element as the text has it. After each change in the scene it compares the scene with `synced`. A change, an addition or a deletion becomes one `replace`:

- One changed element replaces its own bytes. Several elements replace the smallest range that covers them.
- A new element goes after the element before it in the scene, written in the file's indent and line end (a minified file stays minified). A deleted element is removed with its comma, as Excalidraw's own save does, which leaves deleted elements out.
- A new image adds its entry to `files`. `appState`, `source` and `version` are never written once the file has them. An empty file gets a whole file on the first edit, with `source` set to `"margin"`.
- While a gesture runs (drawing, dragging, resizing, rotating, typing in a text box) nothing is sent. One finished action is one `replace`. Only one `replace` is on its way at a time. Scrolling, zooming, selecting and changing the tool change no element and send no `replace`.

Selecting does send a `selection` message, which never reaches the model. Its label is the element's text or its type ("3 shapes" for several), its address is the selected element ids joined by commas in the order the scene has them, and it has no `range`, because a drawing's selection is not a stretch of the text. `about` names the same ids in the file's `elements` array. The page posts it only when the selection differs from the last one sent, and not during a gesture, so a drag sends nothing.

### The agent, undo and conflicts

Every `changed` from Margin (the agent, undo, redo, another program, the page's own `replace` coming back) is applied to the model's text. For each element the page keeps its own unsent change and otherwise takes the text's version, runs `restoreElements` on it and calls `updateScene` with `captureUpdate: NEVER`. The person's zoom, scroll and selection stay. A `changed` that arrives during a gesture is held and applied when the gesture ends. A `rebase` makes the page send its change again against the new text, so on a conflict over one element the person's version wins for that element and the agent's other changes stay as written. A `replace` refused four times in a row is dropped and the text is shown.

Excalidraw's own undo is off: the buttons are hidden and a capture-phase `keydown` listener stops ⌘Z, ⇧⌘Z and ⌘Y from reaching Excalidraw without calling `preventDefault`. The web view reports the key unhandled, Margin's Edit menu sends Undo or Redo to the text, and the text answers with `changed`. Inside an open text box the browser's own undo may take the key first.

### What is hidden, and errors

Hidden: the open, save, export and image export items, the theme toggle (Margin's appearance sets Excalidraw's `theme`), the background colour, undo and redo buttons, the library's link to the online libraries, the links in the help dialog and the welcome screen. The main menu has Find on canvas and Reset the canvas. Links on elements go to Margin as `open`. A file with a syntax error, or JSON that is not an Excalidraw scene, shows the message with the line and column and a hint to open Source. The file is not changed. The drawing shows again when the text reads.

## draw.io files as built

The `drawio` extension (a web type extension, not bundled, version 0.1.0) opens `.drawio` files in the open source editor from github.com/jgraph/drawio. It is not made by or affiliated with draw.io.

### What runs where

`extensions/drawio/build.sh` downloads the tag in `drawio.lock` (`v33.0.9`, commit `cdf72adce764bcc945fab900b1213df3013418ec`) from codeload.github.com, checks its sha256 against that file and copies the files the page needs into `drawio/`, which is not committed. The archive stays in `target/`, which packaging leaves out. What ships is `js/bootstrap.js`, `PreConfig.js`, `PostConfig.js`, `app.min.js`, `extensions.min.js`, `stencils.min.js`, `shapes-14-6-5.min.js`, `styles/`, `mxgraph/css`, `mxgraph/images`, `resources/dia.txt`, `images/` and `img/` (about 39 MB, 16.6 MB packed), and draw.io's `LICENSE` in `licenses/drawio/`. Everything else (the File menu's storage clients, templates, plugins, the math typesetter, the other languages, `integrate.min.js`) is left out. The upstream files are not changed.

The entry is `drawio/index.html`, Margin's own page, because the editor loads `js/` and `styles/` relative to the page and the policy has `base-uri 'none'`. `page/pre.js` sets the editor's settings in the address with `history.replaceState` before `bootstrap.js` runs (offline, no storage, no file menu, no splash, English). `page/main.js` calls `App.main` after `load` and drives the editor it gets. The page's own files are in `page/`: `xml.js` (a tolerant scanner that records where each element sits), `doc.js` (pages and cells with their ranges, and the edits), `model.js` (what the page knows and sends) and `main.js` (the part that needs the editor). The model has no DOM and `node --test` runs it.

### A hand edit is one `replace`

The graph model's change event fires once for each finished action, and the page sends one `replace` for each. It finds the cells named in the event's changes, writes each with `mxCodec` and puts them in the file's style: the line end, the indentation, ` />` or `/>`, and the editor's attribute order (`id`, `value`, `style`, `vertex`, `parent`). A changed cell is written over its own bytes. A new cell goes into the page's `<root>` after its predecessor, a deleted cell goes with its line, and a cell moved to the front or back moves its bytes. The `<mxfile>` start tag, the other pages and every other cell stay byte for byte. A compressed page is written again as a whole, compressed. An added, renamed, moved or removed page changes only the `<diagram>` elements concerned. A file with no text gets a complete uncompressed file with one page. Panning, zooming, selecting and switching pages are not model changes of cells and send no `replace`.

Selecting and switching pages do send a `selection` message, which never reaches the model. Its label is the cell's text, "Connector" or "Shape" ("3 shapes" for several), and its address is `page=<page id> cells=<id>,<id>` with the cells in the order the file lists them. It has no `range`, because a cell's bytes move as the page is edited. `about` names the page and the cells. The page posts it only when the selection differs from the last one sent, and waits while the mouse is down or a label is being edited.

One `replace` is in flight at a time. Cells changed while it is in flight wait, keyed by page and cell. A `rebase` puts the in-flight cells back in the waiting set and writes them again against the new text. So an agent's change to other cells is never overwritten and the person's version of a cell is never lost. When both changed one cell, the person's wins for that cell only.

### Changes from Margin

`changed` is applied to the page's copy of the text. The page then decodes the changed page, compares each cell with the live one by its encoded form, and changes only the cells that differ, in one transaction. A cell the person holds (in flight or waiting) is left alone. The page, zoom, scroll and selection stay, because no root change happens. The editor's own history is cleared afterwards. While the mouse is down or a label editor is open, a change waits and is applied when the gesture ends, after the editor's own handlers have committed it. A compressed page that changes, or a change to the list of pages, loads the file again and keeps the current page.

### Undo reaches the core

⌘Z, ⇧⌘Z and ⌘Y are taken in the capture phase of `window` with `stopImmediatePropagation()` and no `preventDefault()`, so the editor's key handler never runs and WebKit reports the key unhandled. Margin's Edit menu then sends Undo or Redo to the text, which is one undo history for the person's and the agent's changes. The editor's undo and redo buttons and Edit menu items are hidden. Inside an open label editor the browser's own text undo takes the key.

### What is hidden and why

- The logo, the file name, the File menu, storage, sign-in, Help and every link to draw.io's sites. "draw.io" is a registered trademark, and the editor's README asks not to suggest affiliation. The extension's id is `drawio`, its name is ".drawio diagrams" and the only use of "draw.io" in the UI is the editor's label, which names the file format.
- The network. The policy's `connect-src margin-ext:` lets the page read its own bundle with `fetch` and XMLHttpRequest, which the editor needs for `resources/dia.txt`, and nothing else.

### Limits

A file that is a bare `<mxGraphModel>` takes cell edits but not page changes. The agent cannot read a compressed diagram, and a change to one loads the file again. The diagram settings (grid, page size, background) are not written back to the file. Exports, the File menu, templates, math typesetting and languages other than English are not shipped.

## Phase B plan

Phase B turns the design into code. The order is the one in the brief of 22 December. Each step is a commit (or a few) that keeps `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` passing, and each has a scenario the commit proves. Nothing starts until the definition and the spike measurements are approved.

1. Defaults mechanism and one Settings list.
   - `type` and `marginApi` in the manifest and the catalog, the `any` platform key, `bundled`, and the bundled folder at `Contents/Resources/extensions/`.
   - One list in Settings › Extensions, rows for installed, included and available extensions. The separate built-in list goes. `opens_with` reads the old ids.
   - `scripts/bundle.sh` and `scripts/package-extensions.sh` learn the `any` platform and copy the defaults.
   - Scenario: an empty `MARGIN_HOME` with a local catalog lists the defaults as included, and a higher version in the catalog updates one.
2. HTML as a web extension.
   - The web runtime: custom scheme, bridge with frame checks, sandboxed user frame, theme variables, snapshot swap for popovers.
   - The HTML editor, inspector and `render_page` move to `extensions/html/` as web content, with its own HTML, CSS and JavaScript grammars as language contributions.
   - Scenarios: S7 with the fixture page that tries to reach the bridge, S5 (a new version without a core update), S6 (the content process dies, the text survives).
3. Code as a component extension.
   - The component runtime (wasmtime store per tab, deadlines, `.cwasm` cache, crash banner and the plain text fallback) and language contributions loaded from `.wasm`.
   - Every grammar leaves `crates/margin/Cargo.toml` and moves to the extension as a `.wasm` grammar with queries. Plain text stays in the core.
   - Scenarios: S4 for code, S6 with the faulty guest, and a build check that no tree-sitter grammar crate is left in the core.
4. Media preview as a component extension.
   - The `media-view` world as the spike has it, plus drag on the seek bar and `status`. The preview's controls and footer become the guest's layout, drawn by the core's `MediaBar`. The core elements and their gestures stay. Measured with the shipped guest (see "Measurements").
   - Scenario: the A4 run with the shipped guest, and the gesture host test.
5. Markdown as a component extension.
   - The `blocks-editor` world, the core text component keeping the bytes, `input` for Enter, Backspace, paste and the slash menu, popover and panel descriptions, the diagram dialog kept in the core and calling the Mermaid module, and Mermaid as its own module.
   - The agent's tools keep working on the core's text, and undo after an agent turn works.
   - Scenarios: S4 for Markdown, the A5 features one by one, and the byte for byte check that opening and saving a file changes no byte that was not edited.
