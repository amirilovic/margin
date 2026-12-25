# Patches to gpui_platform_linux 0.3.0

Upstream is the crates.io release, which the first commit of this folder copies unchanged. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. Every change is marked "Margin" in a comment or lives in a file named below.

- `src/linux/zoom.rs` (new). Window zoom for Ctrl+ and Ctrl-. A window keeps `zoom` next to its scale, GPUI is told the scale is the display's scale times the zoom, and `set_default_zoom`, `set_window_zoom` and `window_zoom` are exported from the crate root. Each window registers under a key the app reads from its raw window handle: the `wl_surface` pointer on Wayland, the window id on X11.
- `src/linux/wayland/window.rs`. New `zoom` field. GPUI's `scale_factor`, `bounds`, `content_size` and the resize callback report `scale * zoom` and `size / zoom`. The surface, the viewport and the renderer keep the surface's own size and scale, so the drawable stays at the display's resolution. `resize`, `show_window_menu`, `set_client_inset` and `update_ime_position` turn GPUI's zoomed points into surface points. The window opens at the default zoom.
- `src/linux/wayland/client.rs`. Pointer and drag positions are divided by the zoom of the window they belong to.
- `src/linux/x11/window.rs`. The window's `scale_factor` is the display's scale times the zoom, so the logical size follows by itself. A new window keeps the device size the app asked for at the display's scale, so a saved zoom does not make it larger than the screen. `set_zoom` changes it and tells GPUI through the resize callback. The display keeps the unzoomed scale.
- `src/linux/x11/client.rs`. Pointer and drag positions are divided by the window's own scale instead of the display's.
- `src/linux.rs`, `src/gpui_platform_linux.rs`. Declare the module and export the three functions.

Not tried on a real desktop: fractional scaling with a zoom, a window moved between displays with different scales while zoomed, input methods.
