# Third-party notices

Margin is licensed under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). This file lists the
material in this repository that other people wrote: code copied into the tree, fonts, icons and
logos. Each entry names the upstream, the version or revision, the licence, and where the material
lives here. Full licence texts that no vendored folder carries are in `licenses/`.

Cargo dependencies fetched from crates.io or git are not listed here. Each keeps its own licence
in its package.

## Vendored crates

These crates are copied into the tree with changes. Each folder keeps the upstream licence and
`NOTICE` files, and the `vendor/PATCHES.md` beside it describes the changes.

### DeckCraft UI (`deckcraft-ui-egui`)

- Upstream: https://github.com/storytold/deckcraft, `crates/ui-egui`
- Version: v0.20.0, revision `99f845c691382f9d6e38d224cd19b617ac49096d`
- Licence: MIT OR Apache-2.0
- Location: `extensions/deckcraft/vendor/deckcraft-ui-egui/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`, `licenses/`.

### GridCraft UI (`gridcraft-ui-egui`)

- Upstream: https://github.com/storytold/gridcraft, `crates/ui-egui`
- Version: v0.20.0, revision `fc9fd456b700`
- Licence: MIT OR Apache-2.0
- Location: `extensions/gridcraft/vendor/gridcraft-ui-egui/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`.

### FigCraft UI (`figcraft-ui-egui`)

- Upstream: https://github.com/storytold/figcraft, `crates/ui-egui`
- Version: v0.21.0, revision `8484515ecdaa`
- Licence: MIT OR Apache-2.0
- Location: `extensions/figcraft/vendor/figcraft-ui-egui/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`.

### PdfCraft UI and automation (`pdfcraft-ui-egui`, `pdfcraft-automation`)

- Upstream: https://github.com/storytold/pdfcraft, `crates/ui-egui` and `crates/automation`
- Version: v0.23.2, revision `1955e5635f37405e001a086eb00f06762d3296a7`
- Licence: MIT OR Apache-2.0
- Location: `extensions/pdfcraft/vendor/pdfcraft/`. Licence files: `LICENSE-MIT`, `LICENSE-APACHE`,
  `NOTICE`, `ATTRIBUTION.md`, `licenses/`.

### WordCraft UI (`wordcraft-ui-egui`)

- Upstream: https://github.com/storytold/wordcraft, `crates/ui-egui`
- Version: v0.21.0, revision `261c6192c03d90fe6de6ca2ccd4beae37f865159`
- Licence: MIT OR Apache-2.0
- Location: `extensions/wordcraft/vendor/wordcraft/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`, and the font licences in `assets/fonts/`.

### VectorCraft UI (`vectorcraft-ui-egui`)

- Upstream: https://github.com/storytold/vectorcraft, `crates/ui-egui`
- Version: v0.27.0, revision `afcec8a0331eda50a9f2fd5063b6bf8b846bb099`
- Licence: MIT OR Apache-2.0
- Location: `extensions/vectorcraft/vendor/vectorcraft/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`, `licenses/`. The folder also holds the icons,
  cursors, fonts (`assets/fonts/`, with their OFL licence texts) and app icon the crate
  includes from outside its own folder.

### PhotoCraft UI (`photocraft-ui-egui`)

- Upstream: https://github.com/storytold/photocraft, `crates/ui-egui`
- Version: v0.24.6, revision `3d66f4ef4448acd3ff969884df052d4b8cacf2f7`
- Licence: MIT OR Apache-2.0
- Location: `extensions/photocraft/vendor/photocraft/`. Licence files: `LICENSE-MIT`,
  `LICENSE-APACHE`, `NOTICE`, `ATTRIBUTION.md`, `licenses/`. The folder also holds the icons and
  app icon the crate includes from outside its own folder.

### FilmCraft and craft-libs crates (`filmcraft-ui-egui` and five more, `craft-video`, `craft-audio`)

- Upstream: https://github.com/storytold/filmcraft (`filmcraft-codecs`, `filmcraft-export`,
  `filmcraft-platform`, `filmcraft-media`, `filmcraft-interchange`, `filmcraft-ui-egui`) and
  https://github.com/storytold/craft-libs (`craft-video`, `craft-audio`)
- Version: FilmCraft v0.21.1, revision `b2853f13f27f3bafdaf96666f9c5f121bf98f7df`. craft-libs
  revision `a4db799563c9ccd7217e1731ec34c58f6ba57248`.
- Licence: MIT OR Apache-2.0
- Location: `extensions/filmcraft/vendor/filmcraft/` and `extensions/filmcraft/vendor/craft-libs/`.
  Licence files: `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` in each. `vendor/PATCHES.md` lists the
  changes to them, each as one commit. The FilmCraft folder also holds the app icon its crates
  include from outside their own folders.
- The FilmCraft extension is built with Symphonia (MPL-2.0, https://github.com/pdeljanov/Symphonia)
  for the audio containers it reads. It is not vendored: Cargo fetches it from crates.io, and the
  binary links the unmodified crates. MPL-2.0 covers the files of those crates only. Their source is
  at the address above, at the versions in `extensions/filmcraft/Cargo.lock`.

The crates above, the FilmCraft ones included, name the ArtCraft Team in their notices. The ArtCraft
name and logos are trademarks of the ArtCraft Team and are not covered by the licence of the code.

### GPUI platform crates (`gpui_platform_apple`, `gpui_platform_macos`)

- Upstream: https://github.com/zed-industries/zed, published on crates.io as `gpui_platform_apple`
  and `gpui_platform_macos`
- Version: 0.3.0
- Licence: Apache-2.0
- Location: `vendor/gpui_platform_apple/` and `vendor/gpui_platform_macos/`, each with
  `LICENSE-APACHE`.

## Vendored JavaScript

### pi-acp

- Upstream: https://github.com/svkozak/pi-acp, npm package `pi-acp`
- Version: 0.0.36
- Licence: MIT (`licenses/MIT-pi-acp.txt`)
- Location: `vendor/pi-acp/pi-acp.mjs`, built from the npm package by `scripts/vendor-pi-acp.sh`.
  It bundles zod 3.25.76 (MIT), cross-spawn 7.1.2 (MIT), which 2.0.2 (ISC), isexe 2.0.0 (ISC),
  path-key 3.1.1 (MIT), shebang-command 2.0.0 (MIT) and shebang-regex 3.0.0 (MIT), whose licences
  are in `licenses/pi-acp-dependencies.txt`, and @agentclientprotocol/sdk 0.26.0 (Apache-2.0,
  `licenses/Apache-2.0-agentclientprotocol-sdk.txt`).

### Open source diagram editor (`extensions/drawio`)

- Upstream: https://github.com/jgraph/drawio, `src/main/webapp/`
- Version: v33.0.9, revision `cdf72adce764bcc945fab900b1213df3013418ec`
- Licence: Apache-2.0. The upstream has no NOTICE file. Its `LICENSE` is in the extension's archive
  as `licenses/drawio/LICENSE`.
- Location: not committed. `extensions/drawio/build.sh` downloads the tag, checks its sha256 against
  `extensions/drawio/drawio.lock` and copies the files below into `extensions/drawio/drawio/`, which
  is in the archive. They are `js/bootstrap.js`, `js/PreConfig.js`, `js/PostConfig.js`,
  `js/app.min.js`, `js/extensions.min.js`, `js/stencils.min.js`, `js/shapes-14-6-5.min.js`,
  `styles/`, `mxgraph/css/`, `mxgraph/images/`, `resources/dia.txt`, `images/` and `img/`. Every other
  file of the upstream is left out. The files are not changed. Everything in `extensions/drawio/page/`
  is Margin's own code around them, and the entry page `drawio/index.html` is a copy of
  `page/index.html`.
- This is not made by or affiliated with draw.io. The extension shows no draw.io logo and links to none
  of its sites.

## AppImage runtime

### AppImage type 2 runtime

- Upstream: https://github.com/AppImage/type2-runtime, revision `caf24f9f712084686bfc24a70b75e50df0aefb9c`
  (the revision that appimagetool 1.9.1 embeds)
- Licence: MIT (`licenses/MIT-AppImage-type2-runtime.txt`). The runtime statically links musl libc
  (MIT), libfuse (LGPL-2.1), squashfuse (BSD-2-Clause), libzstd (BSD-3-Clause) and zlib. Their
  texts are at the addresses that licence file lists. The libfuse source is at
  https://github.com/libfuse/libfuse.
- Location: the first bytes of every `Margin-<version>-linux-x64.AppImage`. It is not committed.
  `scripts/package-linux.sh` downloads appimagetool 1.9.1, checks its sha256 and lets it write the
  runtime into the file. Margin's own code is not linked with it.

## Fonts

All four typefaces are under the SIL Open Font License 1.1. The embedded name tables of the font
files state the same licence.

### Inter

- Upstream: https://github.com/rsms/inter
- Copyright 2016 The Inter Project Authors
- Licence: SIL OFL 1.1, `licenses/OFL-Inter.txt`
- Location: `extensions/pdfcraft/vendor/pdfcraft/assets/fonts/Inter-*.ttf` and
  `extensions/wordcraft/vendor/wordcraft/assets/fonts/Inter-*.ttf`

### JetBrains Mono

- Upstream: https://github.com/JetBrains/JetBrainsMono
- Copyright 2020 The JetBrains Mono Project Authors
- Licence: SIL OFL 1.1, `licenses/OFL-JetBrainsMono.txt`
- Location: `extensions/pdfcraft/vendor/pdfcraft/assets/fonts/JetBrainsMono-Regular.ttf` and
  `extensions/wordcraft/vendor/wordcraft/assets/fonts/JetBrainsMono-Regular.ttf`

### Dancing Script

- Upstream: https://github.com/googlefonts/DancingScript
- Copyright 2016 The Dancing Script Project Authors, Reserved Font Name "Dancing Script"
- Licence: SIL OFL 1.1, `licenses/OFL-DancingScript.txt`
- Location: `extensions/pdfcraft/vendor/pdfcraft/assets/fonts/DancingScript.ttf`

### Source Sans 3

- Upstream: https://github.com/adobe-fonts/source-sans
- Copyright 2010-2024 Adobe, Reserved Font Name "Source"
- Licence: SIL OFL 1.1, `licenses/OFL-SourceSans3.txt`
- Location: `extensions/wordcraft/vendor/wordcraft/assets/fonts/SourceSans3-Regular.ttf`

## Icons

### Lucide

- Upstream: https://github.com/lucide-icons/lucide (`lucide-static` 1.49.0 for the SVG files)
- Licence: ISC, with the Feather-derived icons under MIT. The text is in
  `extensions/pdfcraft/vendor/pdfcraft/assets/icons/LICENSE-lucide.txt`.
- Location: `extensions/pdfcraft/vendor/pdfcraft/assets/icons/*.svg`, except
  `freehand-highlighter.svg`. DeckCraft also embeds Lucide 1.56.0 paths in its engine, which is
  not part of the vendored crate (see its `NOTICE`).

### Freehand highlighter icon

- Upstream: https://github.com/Combiler01/pdfcraft, revision `e41d774aaad35956985cd084b781a4c4b9e41587`
- Licence: CC0 1.0, `extensions/pdfcraft/vendor/pdfcraft/assets/icons/LICENSE-freehand-highlighter.txt`
- Location: `extensions/pdfcraft/vendor/pdfcraft/assets/icons/freehand-highlighter.svg`

### WordCraft interface icons

- Upstream: https://github.com/storytold/wordcraft, `crates/ui-egui/icons`, revision
  `261c6192c03d90fe6de6ca2ccd4beae37f865159`
- Licence: MIT OR Apache-2.0. The upstream `ATTRIBUTION.md` lists them as original work.
- Location: `extensions/wordcraft/vendor/wordcraft/crates/ui-egui/icons/*.svg`

### Lobe Icons (agent logos)

- Upstream: https://github.com/lobehub/lobe-icons, `@lobehub/icons-static-svg` 1.107.0
- Copyright (c) 2023 LobeHub
- Licence: MIT, `licenses/MIT-LobeIcons.txt`
- Location: `crates/margin/assets/agents/*.svg`. The `width` and `height` are set to 24 and the
  `title` and `style` attributes are removed.

The marks belong to their owners. Margin shows them only to name each agent. The MIT licence covers
the SVG files, not the trademarks.

## Excalidraw extension

The Excalidraw extension (`extensions/excalidraw`) bundles these when `build.sh` runs. Nothing from
them is committed, except the licence texts in `extensions/excalidraw/licenses/`. The archive
carries those texts in its `licenses/` folder.

### Excalidraw

- Upstream: https://github.com/excalidraw/excalidraw, `@excalidraw/excalidraw` 0.18.1
- Copyright (c) 2020 Excalidraw
- Licence: MIT, `extensions/excalidraw/licenses/Excalidraw-MIT.txt`
- Location: bundled into `dist/` of the extension archive.

### React and React DOM

- Upstream: https://github.com/facebook/react, `react` and `react-dom` 19.2.0
- Licence: MIT, copied from the packages into `licenses/React-MIT.txt` and
  `licenses/ReactDOM-MIT.txt` of the archive
- Location: bundled into `dist/` of the extension archive.

### Excalidraw fonts

Excalidraw's fonts, copied into `dist/fonts/` of the archive. The Xiaolai font (Chinese and
Japanese handwriting, 12 MB) is left out.

- Excalifont and Virgil: SIL OFL 1.1, `licenses/OFL-Excalifont-Virgil.txt`
- Assistant: SIL OFL 1.1, `licenses/OFL-Assistant.txt`
- Cascadia Code: SIL OFL 1.1, `licenses/OFL-CascadiaCode.txt`
- Liberation Sans: SIL OFL 1.1, `licenses/OFL-LiberationSans.txt`
- Lilita One: SIL OFL 1.1, `licenses/OFL-LilitaOne.txt`
- Nunito: SIL OFL 1.1, `licenses/OFL-Nunito.txt`
- Comic Shanns: MIT, `licenses/MIT-ComicShanns.txt`
