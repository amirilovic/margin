# Margin

Margin is a macOS editor for any file type. One tab is one file, and each file has its own chat with a coding agent. The agent sees the file, your selection and the editor's state, and its edits show up in the editor as you work. Margin speaks the Agent Client Protocol, so it works with the coding agents that speak it (Claude Code, Codex, Gemini CLI, OpenCode and others).

![Margin editing a Markdown file with the chat beside it](designs/01-main-markdown-light.png)

Margin is written in Rust with [GPUI](https://www.gpui.rs), the UI framework from Zed.

## Status and platforms

Margin is early and changing. Expect rough edges and breaking changes.

- macOS on Apple silicon is supported.
- Windows 11 on x64 is supported. The Windows app is not signed.
- Linux on x64 is in progress. There is no download yet. The core (editing, chat, agents, Settings) builds and runs on Wayland and X11, checked only in headless sessions with software rendering. Audio and video, the HTML rendered view, web extensions and surface extensions say they are not available on Linux yet. Not tried on a real desktop: a real GPU driver, GNOME or KDE, fractional scaling, input methods and screen readers.

## Download

Download the latest release from <https://github.com/amirilovic/margin/releases/latest>. Each release has one zip per platform and a `.sha256` file with its checksum.

### macOS

The file is `Margin-<version>-macos-arm64.zip`, for Macs with Apple silicon. To install it:

1. Unzip the file.
2. Move `Margin.app` to your Applications folder.
3. Open it. macOS asks once whether to open an app downloaded from the internet. Choose Open.

The app is signed with a Developer ID certificate and notarized by Apple. A copy you build from source has a different signature, so macOS may ask again for permissions that the downloaded app already had.

Margin updates itself on macOS and Windows. It downloads a newer version in the background, checks it, and shows "Restart to update" in a banner; quitting installs it too. On Windows this works when the `Margin` folder is in your own user folder. A copy in `C:\Program Files` is not writable for Margin, so the banner offers the release page and you update it by hand. To turn this off, clear Settings > Updates > Update automatically.

### Windows

The file is `Margin-<version>-windows-x64.zip`, for Windows 11 on x64. To install it:

1. Extract the zip into a folder in your own user folder, for example `C:\Users\<you>\Margin`.
2. Start `Margin\margin.exe`.
3. Windows SmartScreen says "Windows protected your PC" and names an unknown publisher, because the app is not signed. Choose More info, then Run anyway.

## Build and run

You need macOS on Apple silicon, the Xcode command line tools, and Rust (stable). Install the first two with `xcode-select --install` and [rustup](https://rustup.rs).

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
