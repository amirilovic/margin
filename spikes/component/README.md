# Component extension spike

The Markdown guest, its `md-native` and `md-wasm` scenarios and the Mermaid bench of the first run are gone: the real extension is `extensions/markdown`, and the harness's `markdown <file> <extension folder>` scenario runs it as the app does. The tables below are the Phase A results.

This spike answers one question for `designs/EXTENSIONS.md`: can a WebAssembly guest supply the behaviour of the code, Markdown and media editors while the core draws, without a slower editor. It builds a host in the Margin core's own terms (gpui, `crates/margin`), three guests, and a harness that measures the guest path and the built-in path under identical conditions.

Nothing here ships. The core changes it needed are in a separate commit (`Expose the media stage, mute and the block splice to views that an extension drives`).

## What is in it

| Path | What |
|---|---|
| `wit/margin.wit` | The interface, package `margin:ext@0.1.0`: `text`, `blocks` and `media` interfaces, worlds `markdown-editor` and `media-view` |
| `guests/markdown` | Markdown guest. Compiles the core's own `doc.rs` unchanged, reparses only the blocks a change touches, returns a splice. Optional `mermaid` feature adds the merman renderer |
| `guests/media` | Media guest. Lays out play, stop, rewind, seek bar, mute and zoom controls and turns presses into commands |
| `guests/faulty` | Test guest that traps or loops on demand |
| `src/runtime.rs` | wasmtime 48 host: component model, epoch deadlines, `.cwasm` cache, error classes (trapped, timed out, dead) |
| `src/markdown.rs` | Host side of the Markdown guest. Applies splices to the core's `Doc`, falls back to a full parse on error |
| `src/media.rs` | Host side of the media guest. Renders the guest's controls around the core's media element, applies commands, pushes throttled state |
| `src/wasm_grammar.rs` | A tree-sitter grammar compiled to `.wasm`, registered with gpui-component by `register_parser_factory` |
| `src/bin/component-spike.rs` | The harness. Scenarios `md-native`, `md-wasm`, `code-native`, `code-wasm`, `ts-bench`, `mermaid-bench`, `media-video`, `media-image` |
| `tests/guests.rs` | Trap test, loop test, equivalence with `Doc::parse` |
| `tests/media_gesture.rs` | Host test: a zoom gesture takes effect before the guest is asked |

Build the guests with `guests/build.sh` (needs `rustup target add wasm32-wasip2`). Make the inputs with `scripts/gen-inputs.py` and `scripts/make-media-fixtures.sh`. The spike is a workspace member through the `spikes/*` glob. The guests are separate workspaces, because they build for `wasm32-wasip2`.

## Method

- Machine: Apple M6, 32 GB, macOS (Darwin 27.3.0). Release build. The window is a real gpui window on the main display, so frames are bound by the 60 Hz display (16.7 ms intervals).
- Typing: `window.dispatch_keystroke` at the editor, 500 to 600 keystrokes spread over the document, one at a time.
- Handler: time to dispatch the keystroke and update the view (the work done inside the key event).
- Key to frame: the keystroke to the end of the first frame whose render started after it. A marker canvas painted last in the window ends the frame. This is the number a person feels.
- Frame CPU: render start to paint end of a frame.
- Scroll: 300 scroll events, frame CPU and the interval between frames.
- Inputs: `large.md` (1.0 MB, Markdown with tables, code, lists and Mermaid fences), `large.rs` (444 KB, 20,018 lines of Rust), an 8,000 line Rust file (under the highlighter's 256 KB synchronous limit), a 1.17 GB H.264 video of 300 s at 1080p, a 4000 by 3000 PNG.
- Native means the path the core has today (`TextEditor`, `MarkdownView` parsing in the core). Wasm means the same view with the guest answering. `--builtin` is the media element driven by its own controls.

## A2 results

Milliseconds unless stated.

### Markdown, 1 MB, 600 keystrokes

| | handler p50 | p95 | max | key to frame p50 | p95 | max |
|---|---|---|---|---|---|---|
| Native (full reparse in the core) | 10.07 | 12.30 | 39.41 | 11.98 | 15.85 | 22.05 |
| Guest (windowed reparse) | 2.53 | 5.06 | 8.70 | 11.63 | 21.18 | 26.38 |
| Guest, first run with a cold compile | 4.47 | 5.24 | 8.90 | 11.85 | 21.97 | 24.22 |

Inside the guest path, a call to the guest including the conversion of its answer takes p50 0.17, p95 0.33, max 0.47. Applying the splice to the core's `Doc` takes p50 0.62, p95 1.44, max 1.69. The guest's first full parse takes about 17 ms. Open time (compile or load, instantiate, first parse): 17.7 ms with the `.cwasm` cache, 60.8 ms on a cold compile (the compile itself is 42 ms for the 369 KB module).

The keystroke cost fell from about 10 ms to about 2.5 ms because the guest reparses a window and the core no longer parses the whole document. The frame still ends on the next display refresh, so key to frame p50 is the same, one refresh. The p95 of key to frame is worse for the guest (21 ms against 16 ms), because the core reseats its list state after a splice, and a frame's CPU is p50 2.3 ms against 0.7 ms for native (p95 7.0 against 1.6). This is a cost the spike did not tune, and it stays inside one 16.7 ms frame. Scroll is the same on both paths (frame CPU p50 1.2 native and 1.2 guest, interval p50 16.7).

Memory: resident size after open and after 600 keystrokes in the 1 MB document.

| | after open | after typing | after scroll |
|---|---|---|---|
| Native | 183 MB | 561 MB | 586 MB |
| Guest | 197 MB | 269 MB | 294 MB |

Native grows about 4 MB per keystroke because the full parse allocates a new document each time and the allocator keeps the pages. The guest path does not, since a splice reuses most blocks. The resident size includes the guest's linear memory, which the spike did not report separately. This is a finding about the baseline, not about extensions.

Equivalence: after the 600 keystrokes the guest's block list equals `Doc::parse` of the final text. The unit test checks the same for typing in five places, with text containing fences, lists and tables.

### Code, 444 KB Rust, 500 keystrokes

| | handler p50 | p95 | max | key to frame p50 | p95 | max |
|---|---|---|---|---|---|---|
| Native grammar | 1.15 | 5.44 | 7.23 | 11.98 | 13.41 | 18.03 |
| Wasm grammar | 1.30 | 2.74 | 32.17 | 11.88 | 14.29 | 33.43 |

The 8,000 line file (under 256 KB, the highlighter parses on the key press):

| | handler p50 | p95 | max | key to frame p50 | p95 | max |
|---|---|---|---|---|---|---|
| Native grammar | 3.59 | 5.64 | 10.04 | 11.56 | 15.01 | 20.05 |
| Wasm grammar | 2.31 | 3.11 | 37.13 | 10.83 | 13.58 | 37.90 |

The max of 32 to 37 ms is the first key after the grammar loads. Scroll frame CPU is p50 1.2 to 2.5 on both.

tree-sitter alone (`ts-bench`, 444 KB, 600 edits): incremental parse p50 0.52 ms native and 0.53 ms wasm, p95 0.59 and 0.60. Highlight query over the visible window p50 0.049 ms for both. First full parse 37 ms native and 29 ms wasm. Query compile 11.2 ms and 7.4 ms. Loading the 1.1 MB grammar module takes 12.6 to 18.6 ms. A wasm grammar runs at native speed because only the lexer and the external scanner run in the module, and the parse tables stay in the host.

What the highlight does with large files: above 256 KB the highlighter in gpui-component edits its tree on each key and reparses in the background after 150 ms. Typed text has no colour until then. This is the same for native and wasm grammars (a screenshot of each, 700 ms after typing into the 444 KB file, shows the same uncoloured text). The harness's late-frame count (`code-*-late`, 350 ms gap) did not separate the paths. Every run reported late frames at about 200 to 340 ms, which is the cursor blink and the 150 ms debounce together, so those numbers are not used for limits.

Registering a wasm grammar needs no change to gpui-component. `LanguageRegistry::register_parser_factory` takes a closure that returns a `Parser` and `Language`, and the grammar and queries load from files at run time.

### Mermaid

The 22.4 MB guest (369 KB plus the merman renderer). Cold compile 1,370 ms, load from the `.cwasm` cache 3.4 ms, instantiate 0.5 ms. Render of three diagrams: 0.05 to 0.08 ms in the guest against 0.03 to 0.06 ms native, and the SVG is byte for byte identical (2,956, 3,663 and 1,879 bytes). The render is cheap. The size and the cold compile are what matter, so the design ships Mermaid as its own module.

### Size wasmtime adds

The spike binary (release, with gpui, gpui-component and the media element) is 69.6 MB without the `wasm` feature and 98.5 MB with it, so 28.9 MB more. That includes wasmtime 52 for components and the second wasmtime (version 48) that tree-sitter's `wasm` feature brings. Those numbers were measured before the move. On 2026-12-23 the workspace moved to wasmtime 48, the version tree-sitter 0.27.3 pins, so one copy is linked. The `margin` release binary was 73,838,896 bytes (73.84 MB) before and is 64,675,872 bytes (64.68 MB) after, which is 9,163,024 bytes (9.16 MB) smaller. Keep the wasmtime version in step with tree-sitter's `wasmtime-c-api-impl`. Building tree-sitter's `wasm` feature still needs `cmake`.

## A3 results

`cargo test -p component-spike`:

- `a_guest_that_traps_leaves_the_host_and_the_text_intact`: the guest traps on a change. The host reports `Trapped`, the core's text includes the change, and a new instance opens from the core's text.
- `a_guest_that_loops_is_stopped_within_its_deadline`: with a 100 ms deadline the call stops after 99.7 to 100.0 ms in repeated runs and reports `TimedOut`. The test allows 2 ms early and 20 ms late. The core's text is intact, the dead session refuses further calls, and a second guest on the same engine runs at once. The first version of the ticker slept 1 ms per tick, and a one millisecond sleep lasts about 1.5 ms on macOS, so the 100 ms deadline ended at 147 ms. The ticker now sleeps until each tick's due time.
- `the_markdown_guest_matches_the_core_parser_for_typing`.
- `a_zoom_gesture_takes_effect_before_the_guest_answers` (A4).

## A4 results, media

Video: a 1.17 GB H.264 and AAC file, 300 s, 1080p. Image: a 4000 by 3000 PNG. Guest controls is the media guest around the core element. Built-in is the element with its own controls.

| | guest controls | built-in |
|---|---|---|
| Open to first frame shown | 7 ms | 5 ms |
| CPU while playing 10 s (percent of one core) | 11.5 | 11.7 |
| Frames drawn per second while playing | 69.4 | 67.9 |
| State updates the guest received per second | 3.98 | not applicable |
| Resident memory after open and at the end | 107 MB | 105 MB |

Time to the first new frame after a seek (milliseconds), to 0 s, 30 s, 150 s, 270 s, 297 s, 90 s and 210 s:

| | 0 | 30 | 150 | 270 | 297 | 90 | 210 |
|---|---|---|---|---|---|---|---|
| Guest controls | 14.5 | 15.1 | 28.1 | 13.5 | 31.7 | 25.4 | 13.7 |
| Built-in | 16.9 | 12.5 | 13.7 | 15.4 | 27.7 | 13.1 | 25.9 |

Every seek lands on the requested position and the first frame shows within two display refreshes. The seeks are the same in both modes, as expected, since the guest only sends a `seek` command. The guest asked for 4 updates a second and received 3.98, from the throttle with a trailing push.

Image, 20 gestures (⌘-scroll zoom steps) and a pan:

| | guest controls | built-in |
|---|---|---|
| Gesture to the frame that shows it, p50 / p95 | 11.9 / 15.9 ms | 3.3 / 10.9 ms |
| Gestures applied before the guest was asked | 20 of 20 | 20 of 20 |
| Gesture to the guest hearing the new zoom, p50 | 189 ms | not applicable |
| Pan after a scroll gesture | origin moved by (-40, -40) | same |
| Guest buttons (zoom in, zoom out, fit, 100%) press to frame | 10.7 to 15.6 ms | 9.4 to 13.4 ms |

The 189 ms for the guest to hear a zoom is the throttle (4 per second) plus the guest call. The zoom is drawn at once. The built-in column shows a lower p50 because the element is the only thing that renders. With the guest the window also draws the control bar, which costs a frame, and the p50 is one display refresh.

Host test: `tests/media_gesture.rs` sends a ⌘-scroll event into the element, then checks, before any clock advance, that the zoom changed and the guest's layout call count is unchanged. After the clock moves past the throttle, the count is one higher and the zoom label the guest drew shows the new percentage.

## A4 with the shipped guest

`component-spike media-video <file> --shipped` and `media-image <file> --shipped` run the same scenarios on the product path: the `extensions/media` guest in a worker thread, the core's `MediaBar` drawing its controls, presses queued to the frame. Same inputs and machine as the tables above.

| | shipped guest | spike guest | built-in |
|---|---|---|---|
| Open to first frame shown | 6 ms | 7 ms | 5 ms |
| CPU while playing 10 s (percent of one core) | 14.1 | 11.5 | 11.7 |
| Frames drawn per second while playing | 69.3 | 69.4 | 67.9 |
| State updates the guest received per second | 3.97 | 3.98 | not applicable |
| Resident memory after open and at the end | 120 and 125 MB | 107 MB | 105 MB |

Time to the first new frame after a seek (milliseconds), to 0 s, 30 s, 150 s, 270 s, 297 s, 90 s and 210 s: 31.5, 27.6, 30.7, 32.4, 44.7, 25.5 and 27.6. The spike guest's press was a direct call and took 13.5 to 31.7. The shipped press is a message to the worker that waits for the next frame, so a seek costs about one frame more. Every seek lands on the requested position.

Image, 20 gestures: gesture to the frame that shows it 12.0 ms p50 and 14.7 ms p95, 20 of 20 applied before the guest was asked, and 184 ms until the guest heard the new zoom (the throttle). The core's keys take the place of the spike guest's zoom buttons, and the buttons' timings (12.8 to 15.4 ms) are those keys through the same path.

Raw output is in the task's `evidence/media-video-shipped.json` and `media-image-shipped.json`. In the app, a click on the seek bar at 920 pt of a 6 s clip moved the position to 2.99 s, and a click on the play button started playback.

## Verdicts

Code. A language contribution (a `.wasm` grammar and its queries, registered with `register_parser_factory`) gives native speed with no change to the highlighter and none to gpui-component. A component extension for code is therefore mostly data: grammars, queries and a selector. The guest-supplied decorations path (the `text-editor` world) is not needed for highlighting and the spike did not build it. Cost: tree-sitter's `wasm` feature needed a second wasmtime when the spike was written (now shared, see "Size wasmtime adds" in the spike README) and needs `cmake` at build time. The 150 ms debounce above 256 KB is a limit of the core's highlighter, and it applies the same to any grammar.

Markdown. The component type works. The guest runs the core's own parser and returns block splices, the core draws them with the existing view, and the keystroke handler is faster than today (2.5 ms against 10 ms at 1 MB), with equal results to the core's parser. The core has to keep the bytes and send small changes, which the spike did. The p95 of key to frame needs tuning of the list state after a splice. Mermaid has to be a separate module.

Media. The component type works. A 94 KB guest supplies the layout and controls, the core decodes and draws, gestures apply in the element before the guest hears about them, and nothing in the guest costs measurable CPU. No frame passes through the guest. A 1.17 GB video seeks to the first frame in 13 to 32 ms.

## What the spike did not do

- The design where the core applies each edit first and the guest answers later, with answers for an older text version dropped. The spike calls the guest inside the key handler to measure what a call costs. Its key to frame numbers are for that arrangement.
- The `input` call for Enter, Backspace, paste and the slash menu (see the Markdown feature map).
- Seek bar dragging (a press is built, a drag is not).
- Decorations from a guest.
- Windows or Linux back ends for the media element.
