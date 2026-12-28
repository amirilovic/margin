# Linux dev environment

Builds, tests and screenshots Margin on Linux without a Linux machine. GitHub's hosted ubuntu-22.04 and ubuntu-24.04 runners run `scripts/linux/dev.sh`, and the results come back as an artifact.

## Run a step from a branch

Push your branch under the name `linux-ci/<branch name with / as ->`:

```sh
git push origin HEAD:refs/heads/linux-ci/feat-2-linux-core
```

Add `--<step>` to run one step: `linux-ci/feat-2-linux-core--core` runs `scripts/linux/steps/core.sh`. Without it the step is `all`, which runs every step in name order. The step comes from the branch name, so no file in the branch picks it.

The push runs `.github/workflows/linux-dev.yml` on both Ubuntu versions, 2 jobs per push. That is the only trigger. A second push to the same branch name cancels the first run. Never force-push; push to a new name with a `-2` suffix instead. Delete the branch when you are done:

```sh
git push origin --delete linux-ci/feat-2-linux-core
```

Read the result:

```sh
gh run list --branch linux-ci/feat-2-linux-core
gh run watch <run id>
gh run download <run id> -D /tmp/linux-dev      # one folder per Ubuntu version
```

The artifact holds `dist/linux-dev/<step>-<session>/`: the step's own files (screenshots, `vulkan-info.txt`) and the compositor log (`wayland.log` or `x11.log`). Cargo's `target` folder is cached between runs of the same branch name.

## Scripts

- `setup.sh` installs the packages in `packages.txt` with apt and the Rust toolchain (from `rust-toolchain.toml`, or stable when there is none). A second run changes nothing.
- `session.sh wayland|x11 -- <command>` starts a headless sway (`WLR_BACKENDS=headless`, `WLR_RENDERER=pixman`) or Xvfb, plus a D-Bus session bus and a private `XDG_RUNTIME_DIR`. It runs the command with `WAYLAND_DISPLAY` or `DISPLAY` set, then stops everything. Its exit code is the command's. Take screenshots inside it with `grim out.png` on Wayland or `import -window root out.png` on X11.
- `vulkan-info.sh` prints the Vulkan driver, the Mesa version, three Vulkan extensions (`VK_KHR_external_memory_fd`, `VK_EXT_external_memory_dma_buf`, `VK_EXT_image_drm_format_modifier`) and the GL renderer.
- `dev.sh <step>` runs `setup.sh`, then `steps/<step>.sh` inside a Wayland session and an X11 session. A step file can narrow that with a line `# sessions: wayland`. A step finds `LINUX_DEV_SESSION` and `LINUX_DEV_OUT` (its output folder) in the environment.
- `steps/smoke.sh` prints `uname -a`, the session type and the `vulkan-info.sh` output, takes a screenshot of a small client, and builds and runs a small Rust program.
- `steps/core.sh` runs `scripts/ci/linux-core.sh` (product build, the `ldd` check, capture build, clippy and every test), then takes screenshots of the capture build in light and dark at zoom 100 and 150.
- `steps/evidence.sh` runs the acceptance checks of the Linux core against the capture build and writes `results.txt` (CRLF edits, Mermaid, zoom across a restart, a second start, recovery after `kill -9`, the fake agent, the not-available cards, the data folder, the missing-portal log line, key to frame). On ubuntu-22.04 the X11 screenshots are black (see the notes below); the checks that read files still run.
- `steps/web.sh` runs the HTML editor's rendered view on the capture build (WebKitGTK in the `margin-webview` helper): screenshots in light and dark, the sandbox checks (the web process's user and PID namespaces differ from the helper's and its root shows no home folder, the cards when the sandbox is blocked or bubblewrap is missing, the fix for Ubuntu 24.04), a popover over the page, a `fetch` over `margin-ext`, a click, a key and a wheel with Save, the bridge drop of a frame's forged message, File > Export > PDF for a Markdown and an HTML file (page counts with `pdfinfo`), a killed `WebKitWebProcess` and a killed helper, each followed by a click on Reload, 60 wheel events with the wheel to frame p95, and last a run with WebKitGTK removed (it puts the packages back). It writes `results.txt`.
- `steps/dmabuf-trial.sh` runs `spikes/linux-surface/run.sh`: it builds the surface trial and runs its scenarios S1 to S6, with logs, screenshots and frame timings in `dist/linux-dev/dmabuf-trial-<session>/`.

- `steps/media.sh` makes an MP4 (H.264, AAC), a WebM (VP9, Opus), an MP3, a WAV and an OGG with `gst-launch-1.0`, opens each in the capture build, and checks duration, size, play, pause, seek, mute and the video frame, with screenshots at 0 s and after a seek. It then hides `libgstreamer-1.0.so.0` and removes `gstreamer1.0-libav` to check the cards. Audio goes to a `fakesink` (`MARGIN_AUDIO_SINK=fake`).
- `steps/gstreamer-availability.sh` reads, in containers, which GStreamer packages the default Ubuntu, Kubuntu and Fedora desktops install and which of those formats play with them. It writes `gstreamer/table.md`.
- `steps/surfaces-<extensions>.sh` (FigCraft, WordCraft, PdfCraft, and GridCraft with DeckCraft, one step each because a cold build of all five does not fit in the 90 minute job limit) call `surfaces-run.sh`, which builds the capture Margin and its extensions, installs them from a catalog it packs into a temporary `MARGIN_HOME`, and checks them: each draws, takes a key and a click, redraws after a resize and saves (S1), the log names the surface mode and the fallbacks work (S2), 20 resizes keep the descriptor counts (S3), the clipboard works between Margin and WordCraft (S4), and key to frame is reported (S5). Results are in `results.txt`. The clipboard checks pass on X11 only. On Wayland the headless sway has no input device, so no Margin window gets keyboard focus, and GPUI's Wayland clipboard does nothing without focus. Not tried on a real Linux desktop: a real GPU driver, a real dma-buf export and the DRM modifier path, hybrid GPUs, tiled images, GNOME and KDE compositors, fractional scaling, input methods, screen readers, and the clipboard on Wayland. Only WordCraft's app reads and writes the clipboard through Margin; the other four apps still use their own clipboard code on Linux, and the Margin clipboard messages carry text only.

- `steps/appimage.sh` builds the AppImage (`scripts/package-linux.sh`), lists it, runs `linux-binary-check.sh`, and builds the same AppImage with the `capture` feature for evidence (`FEATURES=capture`, never released). It runs that one in clean `ubuntu:22.04` and `ubuntu:24.04` containers that hold only the packages of the "Runtime" part of `packages.txt` (with, then without, WebKitGTK and GStreamer) under the session's Wayland or X11 socket, with `--appimage-extract-and-run`. It checks that a Markdown file renders, that the HTML tab names WebKitGTK and a video shows the GStreamer card when they are missing, and that without FUSE the runtime's message appears. It then runs "Add to applications menu…" twice and "Install margin command…" with `$APPIMAGE` set, and checks the files they write. Not tried: a real desktop's menu showing the entry, a real FUSE mount, Fedora and Debian, a real GPU, GNOME, KDE, fractional scaling, input methods and screen readers.

- `steps/filmcraft-tests.sh` runs `scripts/ci/linux-extension.sh filmcraft` (clippy, tests, package, `check.sh`, binary check), lists the archive and the `NEEDED` libraries of the binary, then runs the extension's tests with `FILMCRAFT_EXPECT_GST=1` and again, with `gstreamer1.0-libav` and `gstreamer1.0-plugins-ugly` removed, with the variable unset. It writes `results.txt`.
- `steps/filmcraft-ui.sh` builds the capture Margin and FilmCraft (debug), installs FilmCraft from a catalog it packs into a temporary `MARGIN_HOME`, and opens a small H.264 and AAC clip in light and dark: the player, the Edit tab in the same tab, one cut and Save (the `.fcproj` is written and the clip's checksum is unchanged), the "without sound" status, and, with `gstreamer1.0-libav` removed, the sentence that names the package. Pictures are in `shots/`.
- `steps/alerts.sh` shows Margin's alerts in the capture build. GPUI draws an alert in a box 288 px wide on Linux and does not wrap its detail line, so `crates/margin/src/alert.rs` breaks the text by hand. The step opens alerts with lines of 28 to 48 characters (`alert:` capture step) to find the longest line that fits, then opens the real alerts of "Add to applications menu..." and "Install margin command..." with a 31 character home folder, in light and dark, and keeps the screenshots in `shots/`.

To add a step, add `steps/<name>.sh`. Nothing else changes.

## What the runners lack

- No GPU. Vulkan is lavapipe and GL is llvmpipe, both on the CPU, so timing and driver behaviour say nothing about real hardware. The extension list differs from a real driver's.
- No real compositor. sway with the headless backend and pixman stands in for GNOME and KDE. There are no portals backed by a real desktop, no fractional scaling, no input methods and no screen reader.
- On ubuntu-22.04 in a Wayland session, `vulkan-info.sh` prints `GL renderer: unknown`, because Mesa 23.2's `eglinfo` fails to initialise EGL there (both the wayland and surfaceless platforms). The X11 session on the same image reports llvmpipe, and ubuntu-24.04 reports it in both sessions.
- No real display server features such as a second monitor or a changing scale.

State in each task's notes what was not tried on a real Linux desktop or GPU.

## Known limits of the headless sessions

- On ubuntu-22.04 under Xvfb, the X11 window exists (`xwininfo` lists it) but `xwd` and `import` read black, with the Vulkan and the GL backend alike and with `MESA_VK_WSI_DEBUG` set to `sw`, `linear` or `linux`. ubuntu-24.04 captures fine. The cause was not found; it looks like the Mesa 23.2 software presentation to Xvfb.
- Nothing here ran on a real GPU driver, a real compositor (GNOME, KDE), with fractional scaling, an input method or a screen reader.
- The web view runs every page in WebKit's bubblewrap sandbox and never without it. It needs `bwrap` at the path WebKit was built with (usually `/usr/bin/bwrap`) and unprivileged user namespaces. Ubuntu 24.04 and later restrict those with AppArmor (`kernel.apparmor_restrict_unprivileged_userns=1`) until a profile for `bwrap` is loaded, so the ubuntu-24.04 runner shows the card first and the step then runs the command the card shows. The helper removes `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS` from its environment.
- The web view needs WebKitGTK 2.44 or newer (the helper looks up `webkit_navigation_action_is_for_main_frame` at run time and falls back to the load Margin asked for, so 2.40 loads but cannot tell a frame from the page reliably). `steps/web.sh` did not try: hardware acceleration on a real GPU, a page on a HiDPI or fractionally scaled screen, input methods, copy and paste with another application, drag and drop into the page, a `<select>` popup, `alert()` and file inputs (they are cancelled, not shown), and a real keyboard focus on Wayland (keys are synthetic GDK events).
