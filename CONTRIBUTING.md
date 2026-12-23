# Contributing

Margin is a macOS editor written in Rust with GPUI. This page covers what you need to build it, the checks a change has to pass, and how to open a pull request.

## Tools

- macOS on Apple silicon.
- The Xcode command line tools: `xcode-select --install`.
- Rust, stable, from [rustup](https://rustup.rs). `rustfmt` and `clippy` are part of the default profile. The `wasm32-wasip2` target is needed for the `media` extension: `rustup target add wasm32-wasip2`.
- `cmake` and `jq`: `brew install cmake jq`.
- tree-sitter-cli 0.27.3, for the extensions that build grammars (`code` and `html`): `cargo install tree-sitter-cli --version 0.27.3 --locked --root "$HOME/.local"`, and put `$HOME/.local/bin` on your PATH. `extensions/*/build.sh` installs it for you when it is missing.

## Layout

- `crates/` holds the workspace crates, `spikes/` the experiments.
- `extensions/<name>/` holds one extension each. Each is its own Cargo workspace with its own lock file, and is not part of the root workspace.
- `editors/margin-editor` is the library the surface extensions use.
- `designs/` holds the design documents and the mockups. Read `designs/DESIGN.md` before you change the UI, and match the mockups.

## Checks

Run these from the repository root before you open a pull request:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Code outside tests does not use `unwrap`, `expect` or `panic!`. Clippy denies all three.

The same checks, split by part, are in `scripts/ci/`. CI runs only the parts a change affects, and you can run them locally:

```sh
scripts/ci/affected-test.sh
scripts/ci/publish-test.sh
scripts/ci/workflow-test.sh
scripts/ci/core.sh
scripts/ci/margin-editor.sh
scripts/ci/extension.sh figcraft
```

These scripts keep their Cargo home and target folders in `$HOME/ci/margin`, set with `CI_ROOT`, so a local run does not touch your own `~/.cargo`. Set `MARGIN_CI_NO_GUI=1` to skip the tests that need a window session, a real pasteboard or a GPU. `scripts/ci/README.md` explains what each script does.

Changes under `extensions/<name>/` need a new version in that extension's `margin-extension.json`, because CI publishes each new version of an extension from `main`. Changes to Markdown files do not.

## Open a pull request

1. Branch from `main`. Keep one change in one pull request.
2. Run the checks above.
3. Push your branch and open a pull request against `main`. Say what changed and why.
4. If the change affects the UI, add screenshots in light and dark next to the mockup it follows. Use sample files and a scratch `MARGIN_HOME` (`MARGIN_HOME=$(mktemp -d)`), never your own files or chats.

By contributing, you agree that your contribution is licensed under the MIT and Apache-2.0 licences in this repository, with no extra terms.
