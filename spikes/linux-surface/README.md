# Linux surface trial

How a surface extension's frames reach Margin's window on Linux, the way IOSurfaces do on macOS and shared Direct3D textures do on Windows. The trial has two modes: a Vulkan image whose memory is shared as a file descriptor (dma-buf), and a memfd the host uploads. It also proves that GPUI's Linux renderer can draw such a texture.

It is its own Cargo workspace, because a `[patch]` for the renderer cannot apply to one member of the root workspace. The root `Cargo.toml` excludes it.

| Folder | What it is |
| --- | --- |
| `vk/` | `ash` code shared by both processes: export a BGRA8 image as a descriptor, import it, probe a device, the socket (`SOCK_SEQPACKET` with `SCM_RIGHTS`), memfds, the message types. |
| `child/` | `surface-child`, a plain wgpu 30 program. It makes a Vulkan device on the host's GPU (matched by device UUID), imports each surface, clears it to a colour that changes every frame, draws a moving magenta rectangle, waits for the GPU, and sends `frame`. |
| `host/` | `surface-host`, a GPUI window with a label and the child's frames below it. A separate wgpu 31 device allocates and exports the images. |
| `renderer/` | A copy of `gpui_renderer_wgpu` 0.3.0 with the patch described below. |
| `run.sh` | Scenarios S1 to S6 in a Wayland and an X11 session. The step `dmabuf-trial` of `scripts/linux/dev.sh` runs it. |

The gpui scene types in `vendor/gpui` are widened from Windows to Linux (`SharedSurface`, `Window::paint_surface`, `SurfaceSource::Shared`), see `vendor/gpui/PATCHES.md`. A Linux `SharedSurface` is an id, a raw descriptor, a size, a stride, a mode (`DmaBuf` or `Memfd`) and a frame counter. The host's code owns the descriptor.

## How it works

1. The host starts the child with one end of a socketpair (descriptor number in `LINUX_SURFACE_FD`) and sends `hello` with its mode and the Vulkan device UUID of the renderer's adapter.
2. The host makes a surface and sends `surface` with the descriptor attached. In dma-buf mode the host's own wgpu 31 device creates a linear BGRA8 `VkImage` with exportable memory (`vkGetMemoryFdKHR`) through wgpu-hal's raw handles. In memfd mode it makes a memfd of `width * height * 4` bytes.
3. The child imports the descriptor into its wgpu 30 device (`texture_from_raw` and `create_texture_from_hal`) and draws into it. In memfd mode it draws into a private texture, copies it to a buffer, maps the buffer and writes the rows into the memfd.
4. The child sends `frame` after its GPU work is done, with a `CLOCK_MONOTONIC` time. The host paints the surface with `paint_surface`. The patched renderer imports the descriptor on its own device the first time it sees the surface id (dma-buf), or maps the memfd and calls `queue.write_texture` when the frame counter changed (memfd). It draws one textured quad.
5. After `present` the renderer calls the host's hook. The host measures the time since the child's `frame` and sends `ack`. The child draws the next frame only after the ack, so one frame is in flight.
6. A resize makes new surfaces. The child switches on its next frame. The host then sends `release` for the old id, the child drops its import and answers, and the host frees its image and closes its descriptor after two more presented frames. The renderer drops the texture of any id a frame does not paint.

Mode choice (`choose_mode` in `host/src/app.rs`): the host asks the renderer what its adapter can do. It uses dma-buf only when the renderer's device is Vulkan, `vk::probe` finds a handle type and layout that is both exportable and importable for BGRA8, the device has the extensions enabled, and its own allocator device opens on the same GPU. Otherwise it uses the memfd and logs why. If the child cannot import a surface (`import_failed`), or the renderer cannot (the `failed` hook), the host switches to the memfd without a restart: it makes a memfd surface of the same size and sends it.

Environment knobs of the trial: `SURFACE_SIM_NO_DMABUF=1` (host and renderer act as if the adapter lacked the extension), `SURFACE_SIM_CHILD_IMPORT_FAIL=1` (the child's import fails), `SURFACE_ALLOW_OPAQUE_FD=1` (the probe may choose an opaque descriptor, see below), `WGPU_BACKEND=gl|vulkan` (patched into `WgpuContext::instance`).

## Results

Runs on GitHub's hosted runners, `scripts/linux/dev.sh dmabuf-trial`, in a headless sway (pixman) and in Xvfb, with lavapipe. Mesa and lavapipe versions:

| Runner | Mesa | LLVM | Vulkan loader | Vulkan API of lavapipe |
| --- | --- | --- | --- | --- |
| ubuntu-22.04 | 23.2.1-1ubuntu3.1~22.04.4 | 15.0.7 | 1.3.204.1 | 1.3.255 |
| ubuntu-24.04 | 25.2.8-0ubuntu0.24.04.5 | 20.1.2 | 1.3.275.0 | 1.4.318 |

### Does lavapipe export dma-bufs?

No, on both runners.

- ubuntu-22.04 (Mesa 23.2): lavapipe has `VK_KHR_external_memory_fd` and `VK_EXT_external_memory_host`, but not `VK_EXT_external_memory_dma_buf` and not `VK_EXT_image_drm_format_modifier`.
- ubuntu-24.04 (Mesa 25.2): lavapipe has `VK_EXT_external_memory_dma_buf`, but a linear BGRA8 image reports the dma-buf feature `IMPORTABLE` only, not `EXPORTABLE`. There is no `VK_EXT_image_drm_format_modifier`.

So the host's own rule picks the memfd on both, and the dma-buf code could not run with a real dma-buf. I did not fake it. As a stand-in the probe can choose `VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD` (`SURFACE_ALLOW_OPAQUE_FD=1`), which lavapipe exports and imports on both versions, with the same linear layout. Everything in the trial except the handle type runs unchanged: extension setup on three devices (allocator, child, renderer), image creation and row pitch check, memory export and import, the descriptor over `SCM_RIGHTS`, the adapter UUID match, wgpu-hal texture wrapping, drawing, sampling and the release logic. The runs below labelled `opaque-fd` use it.

Is OPAQUE_FD a sound stand-in? For the same-GPU, same-driver case it exercises the same Vulkan paths and the same Margin code. It does not test what is specific to dma-buf: a driver that accepts a linear image for a dma-buf export, the DRM format modifier path, importing across two different drivers, kernel fence synchronisation, and the compositor. On a hybrid laptop where host and child pick different GPUs an opaque descriptor does not import, while a linear dma-buf still does. That is why the child picks the adapter by the device UUID the host sends.

### S1 to S3: pictures

In each session the screenshot check finds the child's magenta rectangle (about 20% by 30% of the window) below the GPUI label. The label has a fixed colour and its text shows the mode and frame counter.

| Case | 22.04 Wayland | 22.04 X11 | 24.04 Wayland | 24.04 X11 |
| --- | --- | --- | --- | --- |
| memfd (S3) | pass | no picture | pass | pass |
| opaque-fd, the dma-buf stand-in (S1, S2) | pass | no picture | pass | pass |

Screenshots are in `screens/` (`s3-memfd-<runner>-<session>.png`, `s2-opaque-<runner>-<session>.png`).

On ubuntu-22.04 in X11 the host presents frames (the S4 numbers below count them, and the host log reads `READY presented=30`), the window is mapped at 1280 by 800, but both a root capture and a capture of the window itself come back all black, in three attempts each, for the memfd and for the opaque-fd. The same binaries pass on 22.04 Wayland and on 24.04 X11. The cause is not known. One guess is Mesa 23.2's lavapipe X11 presentation into Xvfb, whose pixels may never reach what `GetImage` reads. The task that builds Margin on Linux (`feat/2-linux-core`) also sees black X11 screenshots, so the cause may be the capture method and not the surface code. I did not prove either. S2 and S3 on 22.04 X11 are therefore not shown by a screenshot.

### S4: 300 frames at 1600 by 1000

Time from the child's `frame` to the host's present, over 300 frames, the child sending as fast as the host acks.

| Runner and session | Mode | Frames per second | p50 (ms) | p95 (ms) |
| --- | --- | --- | --- | --- |
| 22.04 Wayland | memfd | 24.8 | 39.18 | 39.74 |
| 22.04 Wayland | opaque-fd | 25.5 | 38.26 | 38.63 |
| 22.04 X11 | memfd | 20.8 | 46.46 | 47.14 |
| 22.04 X11 | opaque-fd | 20.8 | 47.19 | 47.63 |
| 24.04 Wayland | memfd | 25.6 | 37.76 | 38.15 |
| 24.04 Wayland | opaque-fd | 26.9 | 36.69 | 36.97 |
| 24.04 X11 | memfd | 20.9 | 46.03 | 46.87 |
| 24.04 X11 | opaque-fd | 20.8 | 46.87 | 47.46 |

These numbers show the mechanism, not speed. The frame rate is the refresh of the headless output (about 25 Hz for sway, about 21 Hz for Xvfb), because the swapchain is Fifo and one frame is in flight; the latency is about one refresh. Lavapipe renders on the CPU, so a copy through the memfd costs no more than a shared image here. On a GPU the memfd costs a readback and an upload of 6.4 MB per frame at 1600 by 1000, and the shared image costs nothing. The runs are in `summary.txt` of the artifacts, each with its host and child log.

### S5: the fallback rules

| Case | Result |
| --- | --- |
| The adapter lacks `VK_EXT_external_memory_dma_buf` (simulated with `SURFACE_SIM_NO_DMABUF=1`; on 22.04 also real) | The host logs `mode memfd (fallback: ...)` by itself and 60 frames are presented through the memfd. All four runner and session pairs. |
| `WGPU_BACKEND=gl` | On X11 (both versions) the renderer runs on GL, the host logs `the Gl back end cannot share dma-bufs`, picks the memfd and presents 60 frames. On Wayland (both versions) GPUI fails to create a GL surface (`Failed to create surface for any enabled backend`), so no window opens and the rule cannot be observed there. |
| The child's import fails (`SURFACE_SIM_CHILD_IMPORT_FAIL=1`, with the opaque-fd mode) | The child logs `surface 1 failed: simulated import failure` and sends `import_failed`. The host logs `switching to the memfd fallback`, sends a memfd surface, and 60 frames are presented through it with no restart (`by_mode=memfd:60 switched_at=Some(0)`). |

### S6: 20 resizes

The host makes new surfaces between 1600 by 1000 and 800 by 600 twenty times. Descriptors in `/proc/<pid>/fd` before and after: the difference is 0 for the host and for the child, in every case (memfd and opaque-fd, both sessions, both runners). Example, 24.04 Wayland opaque-fd: host 36 before, 36 after; child 7 before, 7 after.

## The renderer patch

For task 7 to copy into `vendor/gpui_renderer_wgpu`. Everything new is in `renderer/src/shared_surface.rs` and `vk/`. Changed functions in the copy of 0.3.0:

- `src/wgpu_renderer.rs`
  - `PodBounds` and `SurfaceParams` are `pub(crate)`.
  - `WgpuPipelines` has a new `surfaces_bgra` pipeline, made in `WgpuRendererCore::create_pipelines` from the existing `vs_surface` vertex shader and the new `fs_surface_bgra`, with the existing surfaces bind group layout. Binding 1 and 2 get the same view.
  - `WgpuRendererCore` has a new field `shared_surfaces`, set in `WgpuRendererCore::new`.
  - `WgpuRendererCore::record_frame` calls `shared_surfaces.prepare(...)` before the depth texture, and replaces the empty `PrimitiveBatch::Surfaces` arm with one draw of 4 vertices per surface.
  - `WgpuRenderer::draw` calls the presented hook after `queue.present(frame)` and `shared_surfaces.retain_painted(...)`.
- `src/wgpu_context.rs`
  - `WgpuContext::create_device` calls `shared_surface::request_device`, which opens the Vulkan device through wgpu-hal's `open_with_callback` with the external memory extensions when the probe passes.
  - `WgpuContext::from_native_adapter_and_device` calls `shared_surface::record_support`, which keeps the device UUID, the backend and the probe result for `surface_support()`.
  - `WgpuContext::instance` reads `WGPU_BACKEND`.
- `src/shaders.wgsl`: new entry point `fs_surface_bgra`, which samples `t_y` and returns `vec4(rgb, 1.0)`.
- `src/gpui_renderer_wgpu.rs`: exports `SurfaceHooks`, `SurfaceSupport`, `set_surface_hooks`, `surface_support`.
- `Cargo.toml`: the `linux-surface-vk` path dependency, the benches and dev-dependencies removed.

Things task 7 must decide or fix, found while writing this:

- The adapter used for allocation is found by UUID from `surface_support()`. In Margin the allocator should be the renderer's own device (it is `WgpuContext::device`), which removes the second device and the UUID match.
- One surface in flight is ack-gated. A real implementation needs two or three surfaces per editor, so the child can draw while the host shows the last finished frame.
- There is no explicit GPU synchronisation between the child's finished work and the host's read, beyond the child waiting for its queue and the ack after `present`. On a real GPU the host's read must be known to be finished before the child draws again (a fence, or `on_submitted_work_done` before the ack).
- The imported texture is created with `cleared = true` on wgpu 31 so wgpu does not zero it on first use. wgpu 30 (the child) has no such argument; the child clears the image every frame anyway.
- `initial_state` is `UNINITIALIZED`, so wgpu transitions the image from `UNDEFINED` layout on first use. For a linear image that kept its content on lavapipe; a tiled image on a real GPU may lose it.
- `vk::probe` is called on every import. Cache it per device.
- The tiling or handle type is not in `SharedSurface`. Both sides derive it from the same probe on the same device. If task 7 wants to support a modifier other than linear, it must carry the modifier and plane layout in the message and in `SharedSurface`.

## Not tried

- Any real GPU driver: Intel (ANV, iris), AMD (RADV, radeonsi), NVIDIA proprietary. A real dma-buf export of a linear image, the `VK_EXT_image_drm_format_modifier` path (written but never executed), cross-process fence behaviour, and tiled images.
- Hybrid laptops where host and child pick different GPUs. The UUID match is implemented and logs `uuid matched: true`; the mismatch case was not run.
- A real compositor (GNOME, KDE), fractional scaling, a second monitor, input methods, screen readers.
- Different drivers on the two sides, for example host on one GPU and child on lavapipe.
- A surface that is resized by dragging the window. The resize test makes the new surfaces from the host's code, not from a layout change.
- Frame pacing against a real display. The p50 and p95 above are one refresh of a headless output.
- The Windows and macOS builds of the widened `vendor/gpui`. The change is behind `cfg(target_os = "linux")` and the Mac gates pass locally, but the Windows build is checked by the Windows CI of the batch.

## Decision:

**Default mode.** A shared Vulkan image exported as a dma-buf (linear BGRA8, `vkGetMemoryFdKHR`, the descriptor sent with `SCM_RIGHTS`), imported by the child's wgpu 30 device and by the renderer's wgpu 31 device. Both picked by `vk::probe` on the renderer's adapter, with the same GPU found in the child by device UUID. This default is chosen from the design and the stand-in runs. A real dma-buf was never exported in this trial.

**Fallback rule.** The host uses the memfd when any of these holds, and says why in its log: the renderer's back end is not Vulkan (`WGPU_BACKEND=gl`, or GPUI chose GL); `vk::probe` finds no handle type that is both exportable and importable for BGRA8 (a missing `VK_EXT_external_memory_dma_buf`, as on lavapipe in Mesa 23.2, or a driver that exports nothing); the allocator device cannot open on the renderer's GPU; the child reports `import_failed`; or the renderer reports that it cannot import. A failure after the start switches to the memfd without a restart.

**Numbers** (1600 by 1000, 300 frames, lavapipe, so mechanism only): memfd 24.8 to 25.6 fps and p50 37.8 to 39.2 ms on Wayland, 20.8 to 20.9 fps and p50 46.0 to 46.5 ms on X11. The opaque-fd stand-in is within 1 ms of the memfd everywhere, because the output refresh sets the pace. 20 resizes leave no descriptor open in either process (difference 0 in all 12 runs of the final CI run: host and child, both modes, both sessions, both runners; the earlier runs gave the same). Full tables above.

**Mesa and lavapipe.** 22.04: Mesa 23.2.1, LLVM 15.0.7, no `VK_EXT_external_memory_dma_buf`. 24.04: Mesa 25.2.8, LLVM 20.1.2, the extension is there but linear BGRA8 is import-only.

**Did lavapipe export dma-buf?** No, on neither. `OPAQUE_FD` worked on both with the same code and is a sound stand-in for the same-GPU, same-driver case: it proved the extension setup, the descriptor passing, the import in two other devices, drawing, sampling, release and the fallback. It does not prove the dma-buf specifics (see Not tried), so task 7 should keep the memfd path reachable and tested, and treat dma-buf as untested on hardware until someone runs it on one.

**Renderer patch for task 7** (copy into `vendor/gpui_renderer_wgpu` with its `PATCHES.md`): `WgpuContext::instance`, `WgpuContext::create_device`, `WgpuContext::from_native_adapter_and_device`, `WgpuRendererCore::create_pipelines`, `WgpuRendererCore::new`, `WgpuRendererCore::record_frame`, `WgpuRenderer::draw`, the `WgpuPipelines` and `WgpuRendererCore` structs, `fs_surface_bgra` in `shaders.wgsl`, the new `shared_surface.rs`, the exports in `gpui_renderer_wgpu.rs`, and the `vk` crate. The Linux `SharedSurface`, `paint_surface` and `SurfaceSource::Shared` are already in `vendor/gpui`.

**Not tried on a real GPU.** Intel, AMD and NVIDIA proprietary drivers; hybrid laptops where host and child pick different adapters (only the UUID selection and its match are exercised); a real dma-buf export; the DRM modifier path; tiled images and the layout transition on first use; cross-process synchronisation on hardware; a real compositor (GNOME, KDE); fractional scaling; 22.04 X11 pictures.
