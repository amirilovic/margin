# Margin

Margin is a macOS editor for any file type. One tab is one file, and each file has its own chat with a coding agent. The agent sees the file, your selection and the editor's state, and its edits show up in the editor as you work. Margin speaks the Agent Client Protocol, so it works with the coding agents that speak it (Claude Code, Codex, Gemini CLI, OpenCode and others).

![Margin editing a Markdown file with the chat beside it](designs/01-main-markdown-light.png)

Margin is written in Rust with [GPUI](https://www.gpui.rs), the UI framework from Zed.

## Status and platforms

Margin is early and changing. Expect rough edges and breaking changes.

- macOS on Apple silicon is supported.
- Windows 11 on x64 is supported. The Windows app is not signed.
- Linux on x86_64 is supported as an AppImage, on Wayland and X11. It is built on Ubuntu 22.04 and needs glibc 2.35 or newer. The AppImage is not signed. It was tried only in headless sessions with software rendering, so a real GPU driver, GNOME or KDE, fractional scaling, input methods and screen readers are untried.

## Download

Download the latest release from <https://github.com/amirilovic/margin/releases/latest>. Each release has one file per platform (a zip for macOS and Windows, an AppImage for Linux) and a `.sha256` file with its checksum.

### macOS

The file is `Margin-<version>-macos-arm64.zip`, for Macs with Apple silicon. To install it:

1. Unzip the file.
2. Move `Margin.app` to your Applications folder.
3. Open it. macOS asks once whether to open an app downloaded from the internet. Choose Open.

The app is signed with a Developer ID certificate and notarized by Apple. A copy you build from source has a different signature, so macOS may ask again for permissions that the downloaded app already had.

Margin updates itself on macOS and Windows, and not on Linux. It downloads a newer version in the background, checks it, and shows "Restart to update" in a banner; quitting installs it too. On Windows this works when the `Margin` folder is in your own user folder. A copy in `C:\Program Files` is not writable for Margin, so the banner offers the release page and you update it by hand. To turn this off, clear Settings > Updates > Update automatically.

### Windows

The file is `Margin-<version>-windows-x64.zip`, for Windows 11 on x64. To install it:

1. Extract the zip into a folder in your own user folder, for example `C:\Users\<you>\Margin`.
2. Start `Margin\margin.exe`.
3. Windows SmartScreen says "Windows protected your PC" and names an unknown publisher, because the app is not signed. Choose More info, then Run anyway.

### Linux

The file is `Margin-<version>-linux-x64.AppImage`, for x86_64. The full text is in [scripts/release/install-linux-x64.md](scripts/release/install-linux-x64.md). In short:

1. Download the AppImage and its `.sha256` into one folder and run `sha256sum -c Margin-<version>-linux-x64.AppImage.sha256`.
2. Run `chmod +x Margin-<version>-linux-x64.AppImage`, then start it. Without FUSE, start it with `--appimage-extract-and-run`.
3. Choose Margin > Add to applications menu... to add Margin and its file types to your applications menu.

Margin does not update itself on Linux. The release's `margin-update.json` lists the AppImage, but Linux builds make no update request. Download the next release by hand.

Two libraries are not in the AppImage. Margin runs without them and says which one is missing.

| System | WebKitGTK 4.1 (2.44 or newer), for the rendered HTML view and web extensions | GStreamer and plugins, for audio and video |
|---|---|---|
| Ubuntu and Debian | `sudo apt install libwebkit2gtk-4.1-0` | `sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav` |
| Fedora | `sudo dnf install webkit2gtk4.1` | `sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugin-libav gstreamer1-plugin-openh264` |
| openSUSE | `sudo zypper install libwebkit2gtk-4_1-0` | `sudo zypper install gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-libav` |
| Arch | `sudo pacman -S webkit2gtk-4.1` | `sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-libav` |

Ubuntu GNOME, Debian GNOME and Fedora Workstation install WebKitGTK by default. Kubuntu, Fedora KDE and other KDE desktops often do not. Without WebKitGTK the HTML tab shows the source. Without GStreamer, or without a plugin for a format, an audio or video file shows a card with the install command and Open with default app. Everything else works without either.

The rendered HTML view runs the page in WebKit's sandbox and never without it. The sandbox needs bubblewrap (`sudo apt install bubblewrap`, `sudo dnf install bubblewrap`, `sudo zypper install bubblewrap` or `sudo pacman -S bubblewrap`, usually installed with WebKitGTK) and unprivileged user namespaces. Ubuntu 24.04 and later restrict those with AppArmor until a profile for `bwrap` is loaded:

```sh
sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict
```

When the sandbox cannot start, the HTML tab shows the source and a card with the reason.

Differences from the Mac: in the rendered HTML view, `<select>` popups, `alert()`, file inputs, drag and drop, the context menu and `target=_blank` links do nothing. Add to applications menu... exists only when you start the AppImage. Not tried on a real Linux desktop: a real GPU driver (Intel, AMD, NVIDIA), GNOME and KDE, fractional scaling, input methods, screen readers, a real sound card, the clipboard between Margin and other Wayland clients, FUSE mounts, and distributions other than Ubuntu 22.04 and 24.04.

## Build and run

On macOS you need Apple silicon, the Xcode command line tools, and Rust (stable). Install the first two with `xcode-select --install` and [rustup](https://rustup.rs). On Linux you need Rust (stable) and the packages in the Build part of `scripts/linux/packages.txt` (the lines before "Session"), installed with `sudo apt install` on Ubuntu 22.04 or 24.04. The commands below are the same on both.

```sh
git clone https://github.com/amirilovic/margin.git
cd margin
cargo run -p margin --bin margin
```

The first build downloads and compiles every dependency and takes a few minutes. To keep your own files and chats out of a trial run, point Margin at a scratch folder:

```sh
MARGIN_HOME=$(mktemp -d) cargo run -p margin --bin margin
```

`cargo run` starts Margin with no extensions installed. Most file types are opened by an extension, and Margin offers to install it from its catalog the first time you open a file that needs one.

To build the app with its default extensions inside, so that every file type opens without a download, you also need `cmake`, `jq` and tree-sitter-cli 0.27.3 (see CONTRIBUTING.md), then run:

```sh
scripts/package-extensions.sh
scripts/bundle.sh
open dist/Margin.app
```

## Extensions

Every file type is opened by an extension. There are three types:

- Surface: a separate process that draws into a shared GPU surface. FigCraft, WordCraft, GridCraft, DeckCraft and PdfCraft are surface extensions.
- Component: a WebAssembly module that runs inside Margin and describes what to draw. Markdown, code and media are component extensions.
- Web: a page in the system web view. HTML is a web extension.

The extensions in this repository are in `extensions/`. [designs/EXTENSIONS.md](designs/EXTENSIONS.md) describes the three types and the catalog. [designs/PROTOCOL.md](designs/PROTOCOL.md) is the protocol a surface editor speaks with Margin.

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md) to build, test and open a pull request. To report a security problem, follow [SECURITY.md](SECURITY.md).

## Licence

Margin is licensed under either of the following, at your option:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

Code, fonts, icons and logos that other people wrote are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), each under its own licence. Unless you say otherwise, a contribution you submit to Margin is licensed as above, with no extra terms.
