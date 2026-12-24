# Patches to gpui_platform_windows 0.3.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. Every change is marked "Margin" in a comment or lives in a file named below.

- `src/zoom.rs` (new). Window zoom for Cmd/Ctrl+ and Cmd/Ctrl-. A window keeps `zoom` next to `scale_factor`, and `scale_factor` is the display's DPI scale times the zoom. `set_default_zoom` and `set_window_zoom` are exported.
- `src/window.rs`. New `zoom` field in `WindowsWindowState`. The first scale factor includes the default zoom.
- `src/events.rs`. A DPI change keeps the zoom. `handle_size_change` is `pub(crate)` so `zoom.rs` can resize the logical size.
- `src/gpui_platform_windows.rs`. Declares the module and exports the two functions.
