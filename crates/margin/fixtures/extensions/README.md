Extension manifests for the core's own tests: the same editors, selectors and languages as `extensions/code`, `extensions/html` and `extensions/markdown`, with no grammar, query or page code. The core's tests never read `extensions/`. The real extensions are checked against the host by `tests/extension_contract.rs`.

The markdown fixture names `fake.module`, which is never loaded: in a test build the blocks guest sees that file name and answers in plain Rust (`component::blocks::fake`).
