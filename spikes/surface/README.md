# Surface spike

A child process draws an egui UI into IOSurfaces, and a GPUI window shows and drives it. This is task T1 in `designs/PLAN.md`.

## Run it

```sh
cargo build -p surface
./target/debug/surface-host                     # opens the window and spawns surface-child
./target/debug/surface-host --selftest <dir>    # runs the scripted checks, writes PNGs and selftest.json, quits
```

`surface-host` looks for `surface-child` next to its own binary. The toolbar has Suspend and Kill child. After a kill the window shows a stopped state with Restart.

## How it fits together

Task T4 moved the protocol, the framing and the Mach channel into `crates/margin-editor-protocol`, which the spike now uses. The spike's own child and host stay here as the minimal example.

| Piece | File | What it does |
|---|---|---|
| Protocol messages | `crates/margin-editor-protocol/src/protocol.rs` | `hello`, `init`, `resize`, `frame`, `frameDone`, `input`, `ime`, `caret`, `cursor`, `suspend`, `resume` and the rest of the editor protocol, as JSON with a `type` tag |
| Control channel | `crates/margin-editor-protocol/src/transport.rs` | 4-byte little-endian length plus JSON over the Unix socket on fd 3, with `bytesLen` support |
| Surface channel | `crates/margin-editor-protocol/src/mach.rs` | Bootstrap-name rendezvous, then IOSurfaces as Mach send rights |
| Editor side | `src/child/` | wgpu on Metal with no window, egui rendered into IOSurface-backed `MTLTexture`s |
| Host side | `src/host/` | Process session, IOSurface allocation, the GPUI view and the self-test |

The rendezvous works like Chromium's `MachPortRendezvousServer`. The host checks in `dev.margin.surface.rendezvous.<host pid>` with `bootstrap_check_in` and passes the name to the child in `MARGIN_MACH_RENDEZVOUS`. The child looks it up, allocates a receive port and sends a send right to it. The host accepts that right only when the audit trailer's pid is a child it spawned. Each `init` or `resize` is preceded by one Mach message that carries both surfaces (`IOSurfaceCreateMachPort`, moved as send rights) and their protocol ids. No global IOSurface ids are used.

The host owns the surfaces. The child wraps each one with `newTextureWithDescriptor:iosurface:plane:` and `wgpu::hal::metal::Device::texture_from_raw`, draws, waits for the GPU, then sends `frame`. The host shows that surface and returns the previous one with `frameDone` 34 ms later. That is two refreshes at 60 Hz, so GPUI is no longer reading it.

## GPUI patch

GPUI 0.3.0's Metal renderer draws only NV12 (`420YpCbCr8BiPlanarFullRange`) pixel buffers and fails the frame for any other format. `vendor/gpui_platform_apple` is the crates.io 0.3.0 source with a port of zed PR #61291, applied through `[patch.crates-io]` in the root `Cargo.toml`:

- `src/metal_renderer.rs`: a `surfaces_bgra` pipeline. `draw_surfaces` sends `kCVPixelFormatType_32BGRA` buffers to a new `draw_bgra_surface`, which binds one `BGRA8Unorm` texture from the CoreVideo texture cache. Unknown formats are logged and skipped instead of failing the frame.
- `src/shaders.metal`: a `surface_fragment_bgra` fragment shader that samples the texture with nearest filtering at native size, linearly when enlarged, and with a box filter of about one tap per texel when reduced (#146).

The root `[workspace]` also has `exclude = ["vendor"]`, so the vendored crate is not a workspace member.

## Choices that differ from the brief

- egui is 0.36.2, not 0.38. egui 0.37 and later need `unicode-properties ^0.1.4`, and `gpui_platform_web` 0.3.0 pins `=0.1.3`, so they can't share a lockfile.
- The text caret does not blink. A blinking caret wakes the child twice a second, which breaks the 0% idle CPU rule.
- egui's fonts have no CJK glyphs. The child loads `/System/Library/Fonts/Hiragino Sans GB.ttc` as a fallback the first time IME text contains CJK characters.
