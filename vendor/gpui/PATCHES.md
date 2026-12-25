# Patches to gpui 0.3.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. Every change is behind `cfg(target_os = "windows")` or `cfg(target_os = "linux")`, so macOS builds are the release's.

- `src/scene.rs`. `PaintSurface` has a `shared` field on Windows and Linux. On Windows, `SharedSurface` is an id, an NT handle value and a size. On Linux it is an id, a raw file descriptor, a size, a stride, a mode (`SharedSurfaceMode::DmaBuf` or `Memfd`) and a frame counter. The descriptor stays owned by the caller.
- `src/window.rs`. `Window::paint_surface(bounds, SharedSurface)` puts a shared texture in the scene on Windows and Linux.
- `src/elements/surface.rs`. `SurfaceSource::Shared`, and `surface()` takes a `SharedSurface`, on Windows and Linux.

The renderer in `vendor/gpui_renderer_d3d11` draws the Windows surface. Upstream `gpui_renderer_wgpu` ignores surfaces, so a Linux build draws nothing for them until the renderer is patched (`spikes/linux-surface/README.md` lists the changes).

## Not tried

The Linux change was built and run only on hosted Ubuntu runners with lavapipe. No real GPU driver, compositor (GNOME, KDE), fractional scaling or hybrid GPU has run it.
