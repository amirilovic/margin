# Patches to gpui_renderer_wgpu 0.3.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`. The first commit of this folder is the release unchanged, except that `benches/` and the `.cargo-ok` marker are left out. The patch makes the renderer draw the shared surfaces of editor processes on Linux (`PrimitiveBatch::Surfaces` was empty). It comes from the trial in `spikes/linux-surface`, which has the measurements.

A surface is a dma-buf (a linear BGRA8 Vulkan image, which the renderer imports on its own device) or a memfd (the renderer maps it and uploads it with `queue.write_texture` when the surface's frame counter changed). Imported textures are cached by surface id and dropped when a frame does not paint them.

- `src/shared_surface.rs` is new. It holds the import and upload code, the support check (`surface_support()`), the allocator (`allocate_shared_surface`, which makes a dma-buf `Surface` on the renderer's own device, so the host needs no second device), and the hooks the host registers (`set_surface_hooks`: a frame with surfaces was presented, a surface could not be used).
- `src/wgpu_renderer.rs`
  - `PodBounds` and `SurfaceParams` are `pub(crate)`.
  - `WgpuPipelines` has a new `surfaces_bgra` pipeline, made in `WgpuRendererCore::create_pipelines` from the existing `vs_surface` vertex shader and the new `fs_surface_bgra`, with the existing surfaces bind group layout. Bindings 1 and 2 get the same view.
  - `WgpuRendererCore` has a new field `shared_surfaces`, set in `WgpuRendererCore::new`.
  - `WgpuRendererCore::record_frame` calls `shared_surfaces.prepare(...)` before the depth texture, and replaces the empty `PrimitiveBatch::Surfaces` arm with one draw of 4 vertices per surface.
  - `WgpuRenderer::draw` calls the presented hook after `queue.present(frame)` and `shared_surfaces.retain_painted(...)`.
- `src/wgpu_context.rs`
  - `WgpuContext::create_device` calls `shared_surface::request_device`, which opens the Vulkan device through wgpu-hal's `open_with_callback` with the external memory extensions when the probe passes. `SURFACE_SIM_NO_DMABUF=1` skips the extensions, to test the fallback.
  - `WgpuContext::from_native_adapter_and_device` calls `shared_surface::record_support`, which keeps the device UUID, the back end and the probe result for `surface_support()`.
  - `WgpuContext::instance` reads `WGPU_BACKEND` (`vulkan` or `gl`).
- `src/shaders.wgsl`: the entry point `fs_surface_bgra`, which samples `t_y` and returns `vec4(rgb, 1.0)`.
- `src/gpui_renderer_wgpu.rs`: exports `SurfaceHooks`, `SurfaceSupport`, `set_surface_hooks`, `surface_support` and `allocate_shared_surface`.
- `Cargo.toml`: a Linux-only path dependency on `margin-editor-protocol` (the Vulkan and descriptor helpers), and the benches and dev-dependencies removed.

`vendor/gpui` has the matching scene types (`SharedSurface`, `Window::paint_surface`, `SurfaceSource::Shared`), see its PATCHES.md. The patch uses `gpui::SharedSurface`, which exists on Windows and Linux only, so the crate is built on Linux only, as GPUI does.

## Not tried

A real GPU driver, a real dma-buf export (lavapipe cannot export one, so the dma-buf path is checked only through the opaque descriptor stand-in `SURFACE_ALLOW_OPAQUE_FD=1`), the DRM format modifier path, hybrid GPUs, explicit GPU sync objects, and tiled images.

## Reduced sprites are box filtered (#148)

- `src/shaders.wgsl`. `fs_poly_sprite` box-filters a sprite that is shown smaller than its texels (the same rule as the Metal surface shader from #146). It reads the footprint, `fwidth(tile_position) * atlas_size`. At most one texel per output pixel on both axes (native size or enlarged) keeps the single linear sample as before. Otherwise it averages `ceil(footprint)` linear taps per axis, at most 16, and clamps each tap half a texel inside the sprite's own tile, because the atlas has no padding. `vs_poly_sprite` passes the tile's bounds in texels as a flat output. This is the path a video frame takes (`img(frame)` draws a `RenderImage` as a polychrome sprite). `fs_surface_bgra` is unchanged.
- `src/wgpu_renderer.rs`. The `sprites` test module draws sprites through `WgpuHeadlessRenderer`.
