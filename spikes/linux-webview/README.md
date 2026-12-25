# Linux web view spike

This spike answers how Margin shows a web page on Linux. Plan A runs a WebKitGTK helper process that renders offscreen and sends the pixels to Margin's GPUI window. Plan B runs the whole app on X11 and embeds the page with wry's child web view.

No real Linux desktop and no real GPU was used. Everything ran on GitHub hosted ubuntu runners (4 CPUs, no GPU) under headless sessions: sway with the headless backend on Wayland, and Xvfb on X11. Rendering was llvmpipe (software OpenGL) and lavapipe (software Vulkan).

## What is in here

- `src/bin/helper.rs`: the helper. It runs a `gtk::OffscreenWindow` with a wry web view, serves pages from the custom scheme `spike://localhost/`, forwards `window.ipc.postMessage` to the host, and copies damaged rows of the offscreen surface into a shared memfd.
- `src/bin/host.rs`: a GPUI window with a drawn 32 px title bar and the page image below it. It starts the helper, turns GPUI mouse, wheel and key events into messages, and runs the scenarios.
- `src/lib.rs`: the wire types (JSON lines over a Unix socketpair) and the shared memory buffer.
- `pages/`: `index.html` (button, field, select, file input, selectable text) and `long.html` (20 screens of rows).
- `run.sh`: the `webkitgtk-trial` step of `scripts/linux/dev.sh`. `run-availability.sh`: the `webkitgtk-availability` step.

The crate has its own workspace and lock, and the root `Cargo.toml` excludes it. Its wry 0.58 build links gtk 0.19, not 0.18.

## How plan A works

1. The helper creates a GTK offscreen window. GTK paints it into a cairo surface and emits `damage-event` with the damaged region.
2. The helper copies those rows into a memfd both processes map. It then sends a `Frame` message (size and damage rect). It sends no further frame until the host answers with an `Ack`, so a slow host never gets flooded and never sees a half-written frame.
3. The host wraps the buffer in a `RenderImage` (BGRA) and draws it with `img()` under its own title bar. On the next frame it drops the old image with `cx.drop_image`.
4. Host input becomes synthetic `gdk::Event`s (button, motion, smooth scroll, key with keyval and hardware keycode, focus) and goes to `gtk::main_do_event`. Mouse events go to the web view's GDK window, key events to the toplevel.
5. Resize sends the new size. The helper resizes the offscreen window, and the next frame carries the new size.

## Results

Sizes: the host window is 1280x800, of which 32 px is the GPUI title bar, so the page is 1280x768 in the fit runs. The S3 runs use a 1280x800 page. Scale factor 1. Numbers are from the last of three CI runs. Each S3 cell shows two runs on the same machine, first with the default WebKit hardware acceleration policy, then with it off (`SPIKE_HW=never`).

| | 24.04 Wayland | 24.04 X11 | 22.04 Wayland | 22.04 X11 |
|---|---|---|---|---|
| WebKitGTK | 2.52.6 | 2.52.6 | 2.50.4 | 2.50.4 |
| Mesa | 25.2.8 | 25.2.8 | 23.2.1 | 23.2.1 |
| GTK | 3.24.41 | 3.24.41 | 3.24.33 | 3.24.33 |
| S3 fps while events ran (default / never) | 57.0 / 59.4 | 55.9 / 59.3 | 53.9 / 58.1 | 55.5 / 58.4 |
| S3 p95 event to frame, ms (default / never) | 20.2 / 14.9 | 20.5 / 17.1 | 47.3 / 16.2 | 37.6 / 29.1 |
| S3 p95 event to render, ms (default / never) | 34.2 / 33.7 | 37.7 / 37.8 | 36.2 / 33.9 | 42.6 / 32.4 |
| Helper copy per frame (ms) | 0.3 | 1.9 to 8.6 | 0.6 | 4.1 to 6.1 |
| Host image build per frame (ms) | 0.3 to 0.4 | 0.4 | 0.6 to 0.7 | 0.6 to 0.7 |

"Event to frame" runs from the host sending a wheel event to the helper's frame arriving. "Event to render" adds the host's next GPUI paint. Both are wall-clock times on a loaded 4-CPU VM, so read them as an upper bound for a desktop. The default policy had lower fps and a higher p95 event to frame in every cell, most clearly on 22.04 Wayland (47.3 ms against 16.2 ms at p95).

- **S1.** The first frame arrived 162 to 1032 ms after the host started, on all four combinations. A whole-screen screenshot shows the GPUI title bar and the page in one window (`screen-s1.png` in the CI artifact).
- **S2.** A click on the button and typing `hello` into the field both reached the page and came back over the bridge (`click_reported=true typed_reported=true field_value="hello"`). The screenshot shows `hello` in the field.
- **S3.** All four combinations passed the 30 fps bar by a wide margin (54 to 59 fps while events ran). The page scrolled to `scrollY` 15360, the end of the 20-screen page.
- **S4.** Resizing the GPUI window from 1280x800 to 900x600 relaid out the page to 900x568 (`innerSize` confirmed). The first frame at the new size arrived 9 to 16 ms after the resize call. The `viewport_ms` field in the logs is a fixed 1.5 s wait, not a measurement.
- **S5.** The selection is readable from the bridge with `window.getSelection()`. That is the route to use. Ctrl+C also reached the helper's own GTK clipboard, and it read back on both sessions. A headless sway never gives the helper real keyboard focus or an input serial, so whether another Wayland client can read that clipboard is not tested.
- **S6.** S1 to S4 hold under X11 as well. X11 copies cost more per frame (1.9 to 8.6 ms) because the cairo surface there is not an image surface, so the helper paints it onto a scratch image first. That is still small next to the frame budget.
- **S7.** Not run. Plan B is only needed if plan A fails S1, S2 or S3, and it did not.

### Hardware acceleration policy

`never`, `always` and `default` all produced non-blank frames. One default-policy run on 24.04 Wayland in the second CI run produced a blank frame (`page_drawn_fraction=0.000`). It did not repeat in any other run, including the same run in the third CI run, so the cause is unknown. Task 6 should keep a way to force `WEBKIT_DISABLE_COMPOSITING_MODE=1` as a fallback. Only software rendering was tried, so nothing here says how a real GPU driver behaves.

### Cost in GPUI

Each frame becomes a new `RenderImage`. Building it took 0.3 to 0.7 ms for 1280x800, and the whole path held 54 to 59 fps. A renderer patch for streaming textures looks unneeded at this size, but this machine has no GPU upload cost to measure. Task 6 should decide with a real GPU.

## Limits found

- **`<select>` popup.** GTK opens it as a separate top-level window, which the compositor places at the screen centre. It is not in the frames and not inside the host window. The host would have to draw its own list.
- **`alert()` and file inputs.** Both open as separate dialogs over the whole screen, outside the frames. Margin needs a handler for script dialogs and for the file chooser.
- **Context menu.** A synthetic right click produced no menu and no frames. A menu would have to be built by the host.
- **Drag and drop, paste, and cross-client clipboard.** Not tried.
- **Hidden helper focus.** On Wayland a helper with no visible window gets no keyboard focus, so keys are injected as synthetic GDK events. On X11 a synthetic focus-in event killed the helper with an XInput `BadWindow`, so the helper sends it only on Wayland.
- **Sandbox.** The runs set `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1`, so the WebKit sandbox was off in every run. A shipped build needs the sandbox working or a decision to run without it.
- **Portals.** The xdg-document-portal leaves a FUSE mount at `$XDG_RUNTIME_DIR/doc` that breaks `rm -r` of the session directory. `run.sh` unmounts it. The dev-env `session.sh` cleanup also unmounts it.

## WebKitGTK 4.1 availability by default package set

This table checks package metadata in Docker containers (`apt-get -s`, `dnf group install --assumeno`, `zypper`, `pacman`). It is not a booted desktop. A real install can differ if the user changed the default package selection. Evidence: `availability/*.txt` in the CI artifact of the `webkitgtk-availability` step.

The minimum is WebKitGTK 2.40, because wry 0.58 enables `webkit2gtk/v2_40` through `linux-body`. The trial found no reason to raise it. It ran on 2.50 and 2.52 and did not test 2.40 itself.

| System | In the default install | Package | Version | Install command |
|---|---|---|---|---|
| Ubuntu 24.04 GNOME | Yes, `ubuntu-desktop` depends on it | `libwebkit2gtk-4.1-0` | 2.52.6 | `sudo apt install libwebkit2gtk-4.1-0` |
| Kubuntu 24.04 | No | `libwebkit2gtk-4.1-0` | 2.52.6 | `sudo apt install libwebkit2gtk-4.1-0` |
| Fedora Workstation 41 | Yes, in the `workstation-product-environment` transaction | `webkit2gtk4.1` | 2.50.1 | `sudo dnf install webkit2gtk4.1` |
| Fedora KDE 41 | No | `webkit2gtk4.1` | 2.50.1 | `sudo dnf install webkit2gtk4.1` |
| Ubuntu 22.04 GNOME (extra) | No | `libwebkit2gtk-4.1-0` | 2.50.4 | `sudo apt install libwebkit2gtk-4.1-0` |
| Debian 12 (extra) | Yes, via the GNOME task | `libwebkit2gtk-4.1-0` | 2.50.6 | `sudo apt install libwebkit2gtk-4.1-0` |
| openSUSE Tumbleweed (extra, package only) | Not checked | `libwebkit2gtk-4_1-0` | 2.54.5 | `sudo zypper install libwebkit2gtk-4_1-0` |
| Arch (extra, package only) | Not checked | `webkit2gtk-4.1` | 2.54.6 | `sudo pacman -S webkit2gtk-4.1` |

All versions are at or above 2.40. Kubuntu and Fedora KDE users need one extra package, so the Linux download page should list the install command per distribution. The version figures are the latest updates at the time of the run, not the release-day versions.

## Not tried

No real GPU driver (Intel, AMD, NVIDIA), no real compositor (GNOME Shell, KDE Plasma), no fractional scaling (scale was 1), no input methods, no screen readers. Also not tried: drag and drop, paste, a real context menu, another client reading the Wayland clipboard, a real keyboard focus on Wayland, and sandbox on. Everything here ran on software rendering in headless sessions.

## Decision

Plan A passed S1 to S6 on Ubuntu 22.04 and 24.04, under Wayland and X11, at 54 to 59 fps for 1280x800 with p95 event to frame under 48 ms. Plan B was not needed. Plan A keeps one native GPUI window on Wayland and avoids forcing the whole app onto X11. The popups, dialogs and context menu need host-drawn replacements, and a real GPU has not been measured.

Decision: plan A
