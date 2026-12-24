# Patches to gpui_renderer_d3d11 0.3.0

Upstream is the crates.io release. Margin patches it through `[patch.crates-io]` in the root `Cargo.toml`.

- `src/directx_renderer.rs`. `draw_surfaces` was empty. It now opens each `SharedSurface` (`OpenSharedResource1` on the renderer's own device, cached by id) and draws it as one polychrome sprite that covers its whole texture, so no new shader is needed. The texture is read as it is when the frame draws. The producer flushes and waits before it announces a frame.
