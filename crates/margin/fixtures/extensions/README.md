Extension manifests for the core's own tests: the same editors, selectors and languages as `extensions/code`, `extensions/html` and `extensions/markdown`, with no grammar, query or page code. The core's tests never read `extensions/`. The real extensions are checked against the host by `tests/extension_contract.rs`.

The markdown fixture names `fake.module`, which is never loaded: in a test build the blocks guest sees that file name and answers in plain Rust (`component::blocks::fake`).

Each fixture's `contributes.fileTypes` and `create` entries are the real manifest's, and `tests/extension_contract.rs` fails when they differ. The media fixture is the real manifest with `fake.module` as its module. The surface fixtures (`figcraft`, `wordcraft`, `gridcraft`, `deckcraft`, `pdfcraft`, `vectorcraft`, `photocraft`) are the real manifests with an empty file as the executable and a one-word file for each template, so they load without the programs.

`zine` and `webdoc` are test extensions for made-up formats (`*.zine` by a component extension, `*.webdoc` by a web one). They show that a type nobody in the core knows still gets its badge, chip, "+" menu entry and Settings row from its manifest.
