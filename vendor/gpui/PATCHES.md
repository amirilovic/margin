# Patches to gpui 0.3.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. Every change is behind `cfg(target_os = "windows")`, so macOS builds are the release's.

- `src/scene.rs`. New `SharedSurface` (an id, an NT handle value and a size) and a `shared` field on `PaintSurface`.
- `src/window.rs`. `Window::paint_surface(bounds, SharedSurface)` puts a shared Direct3D texture in the scene.
- `src/elements/surface.rs`. `SurfaceSource::Shared`, and `surface()` takes a `SharedSurface`.

The renderer in `vendor/gpui_renderer_d3d11` draws it.
