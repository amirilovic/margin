# CI scripts

Every pull request and every push to `main` runs `.github/workflows/ci.yml`. While the repository is public, the `changes`, `extension-versions` and `ci` jobs run on a GitHub-hosted Linux runner (`ubuntu-24.04`) and the build and publish jobs run on a GitHub-hosted macOS runner (`macos-26`, Apple silicon). While it is private, all of them run on a self-hosted runner instead (see "Runner rule" and "Private mode"). The `changes` job decides which parts the change affects. Only those parts are formatted, linted, tested and built.

## Jobs

A full round runs eight Mac build jobs. `core` checks the root workspace and the four extensions that have a `type` in their manifest (`code`, `html`, `markdown`, `media`). One `extension` job each checks the seven surface extensions (`deckcraft`, `figcraft`, `gridcraft`, `pdfcraft`, `photocraft`, `vectorcraft`, `wordcraft`). When `editors/margin-editor` is affected, the `figcraft` job also runs `margin-editor.sh` after `extension.sh figcraft`, in the same target folder. There is no `margin-editor` job. `core` runs when the core or any of those four extensions is affected, and checks only the affected parts. An `extension` job runs for each affected surface extension. `changes`, `extension-versions` and `ci` run on Linux. `extension-versions` runs on pull requests only and fails a pull request that changes a published extension without raising its version (see "Publishing extensions"). It is in the `ci` job's `needs`. The last job, `ci`, always runs and is the only required check on `main`.

## Windows jobs

`windows-core` and `windows-extension` run on GitHub-hosted `windows-2025` runners, on pull requests only. `windows-core` runs when the core is affected. `windows-extension` runs once for each affected surface extension that has a `windows-x64` executable in its manifest, from the `windows_extensions` output of the `changes` job. It is in the `ci` job's `needs`, so a failure blocks the merge, and a skipped job passes. `windows-cache.yml` saves `windows-core`'s cache entry on a push to main, in its own workflow, so a slow or failed build there never delays or stops `publish-extensions`. Publishing waits only for `ci` and `publish-windows-extensions`, which runs on a push to main for the catalog (see below). Hosted minutes go to the Windows jobs only. If a hosted job is refused, fails on billing or waits more than 30 minutes, stop pushing and report. Do not enable paid usage.

## Linux job

`linux-extension` runs on a GitHub-hosted `ubuntu-22.04` runner, on pull requests only, once for each affected surface extension. It reads the `linux_extensions` output of `changes`: the affected surface extensions (no `type` in the manifest) whose manifest names a `linux-x64` executable. `windows-extension` reads `windows_extensions` the same way for `windows-x64`. FilmCraft names a `macos-arm64` executable only, so it has neither job, and `publish-extensions.sh` publishes it with that platform alone. It installs the build packages (`linux-core.sh deps`), then `linux-extension.sh <name>` runs clippy with `-D warnings` and the tests of the extension, packs it with `package-extensions.sh` into `dist/catalog`, and runs `linux-extension-binary-check.sh` on its executable (no GTK, WebKitGTK or GStreamer in `ldd`, nothing needing a glibc newer than 2.35). The job uploads the `linux-x64` archive as `extension-<name>-linux-x64`. It is in the `ci` job's `needs`, and a skipped job passes. Its `rust-cache` restores an entry and saves none.

`linux-core` runs on a GitHub-hosted `ubuntu-22.04` runner, on pull requests only, when the core is affected (the same `core` output as `windows-core`). It installs the build packages and the headless session tools (`linux-core.sh deps`), and no GTK, WebKitGTK or GStreamer, because the core links none of them. It builds the product `margin` and uploads it as `margin-linux-x64-product`, checks its `ldd` output for those libraries, builds the capture `margin` and the fake agent (`margin-linux-x64`), then runs clippy with `-D warnings` and every test inside `scripts/linux/session.sh x11`. It is in the `ci` job's `needs`, so a failure blocks the merge. A push to main skips it, which `verdict.sh` accepts, so the main queue (group `ci-push-main`) never waits for it. `linux-cache.yml` saves the `linux-core` cache entry on main in its own workflow and concurrency group, so a failed cache job stays out of `ci`. Measure the entry before relying on it: the repository cache is at its 10 GB limit, and a Linux entry that does not fit evicts others.

`linux-appimage` runs on the same kind of runner under the same condition. It runs `scripts/package-linux.sh`, which builds `margin` and `margin-webview` in release and writes `dist/Margin-<version>-linux-x64.AppImage` and its `.sha256` with a pinned appimagetool (version and sha256 are in the script; the tool is downloaded at run time and never committed). It then runs `scripts/ci/linux-binary-check.sh` on the AppImage and uploads it as `margin-linux-x64-appimage` for 14 days. The check reads the NEEDED libraries (`readelf -d`) and glibc symbol versions (`objdump -T`) of every ELF file inside. It fails on a library outside the allowlist in the script (what stock Ubuntu 22.04, Debian 12 and Fedora 38 desktops ship), on GTK, WebKitGTK or GStreamer in `margin` (only `margin-webview` may need GTK 3 and WebKitGTK 4.1), and on a glibc symbol newer than 2.35. `linux-binary-check-test.sh` runs the check on saved `readelf` and `objdump` output and runs in the `changes` job. The job is in the `ci` job's `needs`. `scripts/package-linux.sh` counts as core in `affected.sh`.

Scratch builds of a branch go through `linux-dev.yml` (push to `linux-ci/<name>`), which runs `scripts/linux/dev.sh`. The `core` step there runs `linux-core.sh` and the capture evidence.

## Scripts

- `linux-core.sh deps|product|check-product|build|check|warm` is the Linux core job for `x86_64-unknown-linux-gnu`, without the three macOS-only spikes. `check-product` fails when `ldd target/release/margin` lists GTK, WebKitGTK, libsoup or GStreamer. `check` runs the tests under Xvfb through `session.sh x11`. `warm` runs the same clippy, then compiles every test and runs none (`linux-cache.yml`).

- `affected.sh` prints `{"core":bool,"editor":bool,"extensions":[...]}` for a change. It takes `--base <sha> --head <sha>`, `--before <sha> --after <sha>` for a push, or `--paths` with one path per line on stdin. With `GITHUB_OUTPUT` set it also writes `core=`, `editor=`, `extensions=` and `any=` lines, and `core_extensions=` (the affected extensions with a `type`, which the `core` job checks), `surface_extensions=` (the affected extensions without one, one `extension` job each) `windows_extensions=` and `linux_extensions=` (the affected surface extensions with a `windows-x64` or `linux-x64` executable in a manifest). It exits 1 when the editor is affected and `extensions/figcraft/margin-extension.json` does not exist, because the editor checks run in the figcraft job.
- `push-base.sh --after <sha>` prints the base of a push run: the `head_sha` of the newest successful `ci.yml` push run on `main` that is a proper ancestor of `<sha>`, from the `gh api` runs list. On any failure or no match it prints nothing, says why on stderr and exits 0, so `affected.sh --before ""` runs everything. `PUSH_BASE_RUNS` replaces the API call in the tests.
- `affected.sh --windows` and `affected.sh --linux` print `{"core":bool,"extensions":[...]}` for the Windows and Linux jobs: the surface extensions (no `type` in the manifest) among the affected ones that have an executable for that platform in a manifest.
- `windows-core.sh product|check-product|zip|build|check|warm` is the Windows core job for `x86_64-pc-windows-msvc`, without the three macOS-only spikes. `product` builds the product `margin.exe` (release, no `capture` feature) and the workflow uploads it as `margin-windows-x64-product` first. `check-product` runs `windows-binary-check.sh --gui` on it. `build` then makes the capture `margin.exe` (release, with the screenshot hook and a console; staged in `dist/capture`) and `margin-fake-agent`, uploaded as `margin-windows-x64` for the checks on the VM. `check` runs clippy and every test, so the binaries exist even when a check fails. `warm` runs the same clippy as `check`, then compiles every test with `cargo test --no-run` and runs none. `windows-cache.yml` runs `product`, `build` and `warm` so the saved cache holds what a PR's four steps need. rustfmt runs on the Mac only. `zip` packs the product exe with `scripts/package-windows.sh` and an empty catalog, unpacks the result with System32 `tar.exe -xf` as the updater does, and runs the unpacked `margin.exe --version`, so a release zip that Windows cannot open fails on the pull request, not on a release tag.
- `package-windows-test.sh` tests `scripts/package-windows.sh` with a stand-in `margin.exe`: a bsdtar writes a zip with the program and the catalog in it, and a tar that writes a plain tar file for a `.zip` name, as Git Bash's GNU tar does, makes the script fail. The `changes` job runs it with the other script tests; where no bsdtar exists it skips the first case and says so.
- `windows-binary-check.sh [--gui] <exe>...` fails when an exe imports a DLL that a stock Windows 11 does not ship (an allowlist plus `api-ms-win-*`) or, with `--gui`, does not use the GUI subsystem. `pe_imports.py` reads the headers. `.cargo/config.toml` links the C runtime statically (`crt-static`), so no Visual C++ redistributable is needed. Run it on any Windows exe from the Mac too.
- `publish-windows-extensions` runs on a push to main, once for each surface extension. `windows-publish-plan.sh` skips the build when the published `index.json` already lists that version with a `windows-x64` archive. Otherwise `windows-extension-publish.sh` makes a release build and packs it, and the archive goes up as the artifact `publish-<name>-windows-x64`. `publish-extensions` needs this job, downloads those artifacts and passes the folder as `WINDOWS_DIR`. See "Publishing extensions" for the rule that joins the three platforms.
- `publish-linux-extensions` runs on a push to main on `ubuntu-22.04`, once for each surface extension, as `publish-windows-extensions` does. `linux-publish-plan.sh` skips the build when the published `index.json` already lists that version with a `linux-x64` archive. Otherwise `linux-extension-publish.sh` makes a release build, packs it and checks its libraries, and the archive goes up as the artifact `publish-<name>-linux-x64`. `publish-extensions` needs this job too, downloads those artifacts and passes the folder as `LINUX_DIR`.
- `windows-extension.sh <name>` is the Windows extension job: clippy and tests of one surface extension, then `package-extensions.sh` into `dist/catalog` and `windows-binary-check.sh` on the extension executables. The job uploads the `windows-x64` archive as `extension-<name>-windows-x64`.
- `scripts/windows/install-on-vm.sh` puts the product exe (and only that) in `C:\Margin` on the VM, after the same binary check. `scripts/windows/run-on-vm.sh` downloads the capture artifacts for a PR and runs `scripts/windows/evidence.ps1` on a Windows 11 VM.
- `workflow-test.sh` checks `ci.yml` (see "Runner rule"). The `changes` job runs it next to `affected-test.sh`, `publish-test.sh` and `core-names-test.sh`.
- `setup-hosted.sh` prepares a hosted runner (see "Hosted runners").
- `affected-test.sh` tests `affected.sh` and `verdict.sh`. The `changes` job runs it before deciding anything.
- `verdict.sh` reads `toJSON(needs)` on stdin. It exits 1 if any job result is not `success` or `skipped` (for example `failure` or `cancelled`), and 0 otherwise.
- `env.sh <part>` sets the Cargo home, target folder and flags. Every job script sources it. It also defines `ci_run <command...>`, which prints `ci_run: <command>` to stderr, then runs the command through `buildslot --` when `buildslot` is on the PATH and directly otherwise.
- `core-names.sh [root]` fails when core code names a bundled extension or one of its file types, so the core has no format-specific parts (designs/EXTENSIONS.md). Core code is every `crates/*/src/**/*.rs` and `crates/*/build.rs`. The words come from the manifests with `"bundled": true`: each `id`, `name`, file editor `label`, `<id>.<editor id>` and component module name, matched case-insensitively as whole words, also inside identifiers (`MarkdownView`, `markdown_source`), and every selector and language selector as a file type, matched in string literals only (`"md"`, `"*.png"` and `"untitled.html"` hit, `serde_json` does not). The generic words `code` and `media` are free, "Media preview" as a phrase is not. Comments count. It prints `file:line: word` for each hit and exits 1, or one summary line and exits 0. Exempt: `#[cfg(test)]` items, files under a `tests/` folder, `tests.rs`, `crates/*/fixtures/`, `crates/margin/src/capture.rs` and the `capture/` folder that replaced it, the fake agent binary, and regions between `// core-names: allow <reason>` and `// core-names: end`, or one line ending in `// core-names: allow <reason>`. An allow comment without a reason fails. Mark regions for migration data, the chat and web view image and MIME tables, the app's own icon and data file names, and the web view host's page format. Rename anything else in general terms. `core.sh` runs it first. `core-names-test.sh` tests it on temporary trees, one case per form and per exemption, and the `changes` job runs it next to `affected-test.sh`.
- `core.sh` reads `CI_CORE` (default `true`) and `CI_CORE_EXTENSIONS` (a JSON list, default every extension with a `type`). With `CI_CORE` true it runs `core-names.sh`, `cargo fmt --check`, clippy with `-D warnings`, `cargo tree`, tests, and a build of the `margin` binary. It runs `extension.sh <name>` with `CI_SKIP_CONTRACT=1` for each name in `CI_CORE_EXTENSIONS`, as a child process. Then it runs the contract target once for each bundled extension (when `CI_CORE` is true) and each name in `CI_CORE_EXTENSIONS`, running `build.sh` first for those `extension.sh` did not package. It ends with `df -h /`. The core's own tests never read `extensions/`.
- `margin-editor.sh` checks `editors/margin-editor` through the FigCraft workspace, because the crate has no lockfile of its own. The figcraft `extension` job runs it after `extension.sh figcraft` when the editor is affected, and reuses that step's `ext-figcraft` build. It runs rustfmt, clippy through clippy-driver, and its tests.
- `extension.sh <name>` checks one extension: `cargo fmt --check` (without `--all`, so vendored crates and margin-editor stay out), clippy, tests, then `check.sh` if the extension has one (for a component or web extension, without the `.wasm` files), then `scripts/package-extensions.sh` with `PROFILE=debug` into a temporary catalog folder. A surface extension's `check.sh` runs after that, on the debug binary the package step built (the packaged copy is stripped), and its `host-check.sh`, if it has one, runs after `check.sh` with the built binary and the core's target folder. FilmCraft's `check.sh` runs `scripts/check-codecs.sh all`, and its `host-check.sh` copies `filmcraft-margin` into the core's `debug` folder and runs the `edit_filmcraft` chat test, which fails if it skips itself. For a component or web extension it also runs `cargo test -p margin --test extension_contract` with `MARGIN_EXTENSION_DIR` set, in the core's target folder, after the package step has built the extension's files. `CI_SKIP_CONTRACT=1` skips that run; `core.sh` sets it and runs the contract itself.
- `publish-extensions.sh [--dry-run]` publishes new extension versions to the `extensions` GitHub release (see "Publishing extensions"). `publish-test.sh` tests it against a fake GitHub backend and a stub packager, offline and without cargo. The `changes` job runs it next to `affected-test.sh`.
- `trim-cache.sh <dir> <limit-GB>` runs `scripts/sweep-build.sh` on a folder over its limit, and deletes it if it is still over.
- `install-runner.sh` installs a self-hosted runner as a LaunchAgent, and tree-sitter-cli 0.27.3 into `$HOME/.local`. It skips steps that are already done. Run it as `RUNNER_NAME=<name> scripts/ci/install-runner.sh`; there is no default name.

The job scripts run their heavy commands through `ci_run`, so they use `buildslot --` when it is installed (the self-hosted runner has it) and run the command directly when it is not (hosted runners). `publish-extensions.sh` does the same through its `BUILDSLOT` variable.

The extensions that ship grammars (`code`, `html`) run `build.sh`, which needs the tree-sitter CLI 0.27.3 in `$HOME/.local/bin` (set `TREE_SITTER` to use another path) and `cmake` on the PATH. `install-runner.sh` installs the CLI, and `build.sh` installs it into `$HOME/.local` itself when it is missing. Install `cmake` with `brew install cmake`, which the script does not do.

`media` has a Rust guest. Its `build.sh` adds the `wasm32-wasip2` target with rustup and builds `media.wasm` from the extension's own lock.

## Which parts a change affects

The first matching row wins for each path. The results of all paths are combined.

| Path | Core | margin-editor | Extensions |
|---|---|---|---|
| `*.md` anywhere, `designs/**` | no | no | none |
| `extensions/<name>/margin-extension.json` | yes | no | `<name>` |
| `extensions/<name>/**` | no | no | `<name>` |
| `editors/margin-editor/**` | no | yes | all |
| `crates/margin-editor-protocol/**` | yes | yes | all |
| `crates/margin/**`, `crates/margin-agent/**`, `crates/margin-agent-cli/**`, `crates/margin-control/**`, `scripts/bundle.sh`, `spikes/**`, `vendor/**`, root `Cargo.toml`, root `Cargo.lock` | yes | no | none |
| `scripts/package-extensions.sh` | no | no | all |
| `.github/**`, `scripts/ci/**`, `scripts/sweep-build.sh` | yes | yes | all |
| anything else | yes | yes | all |

A new crate or a new top-level folder falls under "anything else", so it runs everything. A push run compares its head with the head of the newest successful main run (see "Runs on main"). When there is no such run, or it is not an ancestor of the head, everything runs. Extension names come from `extensions/*/margin-extension.json` at the head commit.

## Runs on main

All push runs on `main` share the concurrency group `ci-push-main`, and `cancel-in-progress` is true only for pull requests. So one main run is in progress and at most one waits behind it. A newer push replaces the waiting run, which is cancelled before any job starts. A running main run is never cancelled by a push, so `publish-extensions` is never interrupted. The cost is that the next main push waits for the running run to finish, including `publish-windows-extensions` and `publish-extensions`. Pull request runs have their own group per PR number and do not wait for main.

A replaced run never tested its changes. So a push run does not compare with `github.event.before`. `push-base.sh` gives it the head of the newest successful main run, and `affected.sh` selects everything changed since then. The log of the `changes` step shows both `github.event.before` and the base used. A main run whose `publish-extensions` failed is not successful, so the next run tests that range again.

## Publishing extensions

The `publish-extensions` job runs after the `ci` job, only for a push to `refs/heads/main` whose `ci` result is `success`, also when some build jobs were skipped because the change did not affect them. Its condition starts with `!cancelled()`. Without a status function GitHub applies `success()`, which is false when any earlier job in the chain was skipped. It never runs for a pull request. It is the only job with `permissions: contents: write`, and its token is `secrets.GITHUB_TOKEN`. It is not in the `ci` job's `needs`, so `ci` stays the only required check. The workflow-level group (see "Runs on main") keeps two main runs, and so two publishes, from overlapping, and a job-level group `publish-extensions` with `cancel-in-progress: false` stays as well.

`scripts/ci/publish-extensions.sh` reads the release with the tag `extensions` and its `index.json`, then decides for each extension, before it builds or uploads anything. A failed check stops only that extension:

- Not in the index, or a higher version than the index: publish.
- Same version and same `source` fingerprint: skip.
- Same version and a different fingerprint (or an entry with no fingerprint): fail, naming the extension, and publish nothing for it. Raise its version. The fingerprint is the sha256 of `git ls-tree -r HEAD -- extensions/<name>` without `*.md` paths.
- Lower version than the index: fail, and publish nothing for it.

Platforms. A surface extension has one archive for each of `macos-arm64`, `windows-x64` and `linux-x64`. The packager makes the Mac archive. The Windows and Linux archives come from `publish-windows-extensions` and `publish-linux-extensions`, which `publish-extensions` downloads into the folders named by `WINDOWS_DIR` and `LINUX_DIR`. With those folders set, as in `ci.yml`, a new version of a surface extension is published with all three archives or not at all. When one of them is missing, the script names it (`publish-extensions: <id> <version> has no <platform> archive; a version is published with all platforms or not at all`), publishes nothing for that extension, and the run ends red. A version that is already published without one of the platforms, with the same source fingerprint, gets only the missing archive added to the release and to its index entry. Nothing already uploaded is replaced, and the entry's other platforms stay as they are. When that archive is not built yet, the script notes `has no <platform> archive yet; not added` and exits 0. With neither folder set (a local run, or the `extension-versions` dry run), only the Mac platform counts. A component or web extension has one `any` archive and no platform build.

A failed check does not block the others. Every extension that passes is still published, and the run ends with exit status 1 and a last stderr line `publish-extensions: needs a new version: <ids>`. With nothing to publish and no failed check it exits 0. Otherwise it creates the release if it is missing (prerelease, not the latest release) and publishes the extensions one at a time, in name order. For each one it packages the new version with `scripts/package-extensions.sh` (release profile, one target folder per extension through `env.sh`), uploads its archives, and replaces `index.json` with one that also lists it. The swap uploads the index as `index.json.new`, deletes the old `index.json`, and renames the new file, trying the rename up to 3 times. Nothing else runs between the delete and the rename, so `index.json` is missing for two requests. A run that fails or is cancelled keeps the extensions it already published, and the next run continues with the rest. An archive that is already in the release, left by a run cut before its index, is not uploaded again; its sha256 and size go into the index. A published archive is never replaced or deleted. Only an asset whose `state` is `uploaded` counts. An archive or `index.json.new` left half uploaded is deleted and uploaded again. If a run was cut between the delete and the rename, the release has an uploaded `index.json.new` and no `index.json`. The next run reads that file as the published index and renames it first, even when a version check then fails. An extension that fails to build is named on stderr (`publish-extensions: <name> failed to build`) and writes nothing. The others are still published, and the job ends red. The first run builds all nine extensions one after another and is slow, but each one is published as soon as it is built.

The job runs on the same runner kind as the other build jobs. On a hosted runner it runs `setup-hosted.sh` first and has no cache of compiled code.

### Signing the macOS executables

The macOS archives hold executables signed with the Developer ID Application certificate of the app, with the hardened runtime and a secure timestamp. They are not notarized. Margin downloads them with `curl`, which sets no quarantine flag, and a bare executable cannot hold a stapled ticket.

`publish-extensions` has `environment: release` and is the only job in `ci.yml` that reads `DEVELOPER_ID_P12` and `DEVELOPER_ID_P12_PASSWORD`. It never reads the notary secrets. Its steps, in order:

1. `Is there an extension to publish` runs `publish-extensions.sh --dry-run` and sets `publish=true` when it lists a version to publish or a platform to add, or when it fails. Most pushes to main publish nothing, and then none of the next steps runs except the last.
2. `Check the signing secrets` runs `scripts/release/check-secrets.sh --certificate-only`. A missing or wrong secret fails the job with the message of `check-secrets.sh` and nothing is published.
3. `Import the signing identity` runs `scripts/release/keychain.sh setup` and passes the identity hash and the keychain path on as step outputs.
4. `Publish new extension versions` runs with `SIGN_IDENTITY` and `SIGN_KEYCHAIN` set. `publish-extensions.sh` leaves both in the environment of the packager, and `package-extensions.sh` signs each executable with them after `strip`.
5. `Remove the keychain and decoded files` has `if: ${{ always() }}` and runs `keychain.sh cleanup`.

The secrets appear only in the `env:` of a step. `workflow-test.sh` fails when another job names one of the two, when they appear at job level or in a `run:` line, when a notary secret or any secret other than `GITHUB_TOKEN` is named, or when the job lacks `environment: release` or the cleanup step. Because `publish-extensions` runs only for a push to main, no job that runs for a pull request names a secret. `publish-test.sh` checks that the packager receives `SIGN_IDENTITY` and `SIGN_KEYCHAIN` when they are set and sees neither when they are not.

Without `SIGN_IDENTITY` the packager signs ad hoc, as before. `HARDENED_RUNTIME=1` adds the hardened runtime to that ad hoc signature, to try it on a Mac without a certificate. `SIGN_IDENTITY`, `SIGN_KEYCHAIN` and `HARDENED_RUNTIME` are documented in the header of `scripts/package-extensions.sh`. To check an archive:

```sh
codesign -dvvv <unpacked>/bin/<name>-margin
```

It shows `flags=0x10000(runtime)`, a `Timestamp` line and `TeamIdentifier=XL5W32NQ9P`. An ad hoc signature shows the runtime flag only with `HARDENED_RUNTIME=1` and no timestamp.

A change to an extension's files without a version bump fails this job on `main`, but the other extensions are still published. The `extension-versions` job runs the same dry run on every pull request, on Linux, with `github.token` (`contents: read` is enough to read the release). On a pull request `actions/checkout` checks out the merge commit, so it checks what `main` will hold after the merge, and the rule is in this script only.

To see what a run would do without writing anything:

```sh
GITHUB_TOKEN=$(gh auth token) scripts/ci/publish-extensions.sh --dry-run
```

## Run locally

From the repo root:

```sh
scripts/ci/affected-test.sh
scripts/ci/publish-test.sh
scripts/ci/workflow-test.sh
git diff --name-only origin/main... | scripts/ci/affected.sh --paths
scripts/ci/core.sh
scripts/ci/margin-editor.sh
scripts/ci/extension.sh figcraft
```

The job scripts use the CI Cargo home and target folders below, never `~/.cargo/registry`, `~/.cargo/git` or the checkout's `target/`. Two cargo processes on one Cargo home once broke a git dependency checkout.

## Caches

`CI_ROOT` defaults to `$HOME/ci/margin`.

| Folder | Limit |
|---|---|
| `$CI_ROOT/target/core` | 40 GB |
| `$CI_ROOT/target/ext-<name>` (margin-editor uses `ext-figcraft`; the `core` job also trims the folder of each extension in `CI_CORE_EXTENSIONS`) | 15 GB each |
| `$CI_ROOT/cargo-home` | 10 GB |

On the self-hosted runner each job trims its folders at the end, even when it failed. A hosted runner starts empty, so there is nothing to trim. The first run clones the extensions' git dependencies into the CI Cargo home and is slow.

## Runner rule

Two expressions are in use. The `changes`, `extension-versions` and `ci` jobs only read the repository and run shell scripts, so they use the Linux one:

```yaml
runs-on: ${{ github.event.repository.private && fromJSON('["self-hosted","macOS","ARM64","margin"]') || 'ubuntu-24.04' }}
```

`core`, `extension` and `publish-extensions` need macOS, so they use the macOS one:

```yaml
runs-on: ${{ github.event.repository.private && fromJSON('["self-hosted","macOS","ARM64","margin"]') || 'macos-26' }}
```

When the repository is private both resolve to the four self-hosted labels. Otherwise the first resolves to `ubuntu-24.04` and the second to `macos-26`. A public repository must never reach a self-hosted runner, because a pull request from a fork would run its code there. `runs-on` cannot read `env` or a job output, so the expression is repeated in each job. The `a && b || c` form is safe here because a `fromJSON` array is always truthy.

`workflow-test.sh` reads `ci.yml` with awk and fails when:

- a job resolves to a label set that contains `self-hosted` while the repository is public;
- a macOS job does not resolve to exactly `self-hosted, macOS, ARM64, margin` while it is private, or any job resolves to a hosted macOS label while it is private;
- the macOS jobs do not use the same expression, or the hosted label is not `macos-<number>` (so never `macos-latest`, `-large`, `-xlarge` or `-intel`);
- a job other than `changes`, `extension-versions` and `ci` resolves to a Linux label while public, or `core`, `extension` or `publish-extensions` does not resolve to `macos-<number>`;
- `changes`, `extension-versions` and `ci` do not use the same expression, or the hosted label is not `ubuntu-<number>.<number>` (so never `ubuntu-latest` or `ubuntu-24.04-arm`), or they do not resolve to exactly the four self-hosted labels while private;
- a job other than `publish-extensions` can write, `publish-extensions` can run for anything but a push to `refs/heads/main`, or the top-level permissions are not `contents: read`;
- `extension-versions` is missing, can run for anything but a pull request, or is not in the `needs` of `ci`;
- a `uses:` is not pinned to a 40-character commit SHA with a `# vX.Y.Z` comment.

It then checks each rule against a scratch copy of the workflow that breaks it. Set `CI_WORKFLOW` to check another file; the scratch copies are skipped then.

A job for another platform (a Windows job, for example) may use a hosted label of its own in both modes.

## Hosted runners

A hosted job sets `MARGIN_CI_NO_GUI=1`, `CARGO_PROFILE_DEV_DEBUG=none` and `CARGO_PROFILE_TEST_DEBUG=none` in its job `env`. The workflow sets the three to an empty string on a private run, and `env.sh` treats an empty value as unset. The missing debug info keeps the target folder small on a runner with limited disk.

Each job then runs, only when the repository is public:

1. A step that sets `CI_ROOT` to `$HOME/ci/margin` for the later steps.
2. `actions/cache/restore` for the Cargo registry index and cache, the git database and the tree-sitter binary.
3. `setup-hosted.sh`.
4. For PDFCraft only, a step that sets `CARGO_HOME`, `CARGO_TARGET_DIR` and `CARGO_INCREMENTAL` for the later steps, then `Swatinem/rust-cache` (see "Saved PDFCraft build").
5. The job script.
6. `actions/cache/save`, on a push to `main` only.

`setup-hosted.sh` refuses to run unless `RUNNER_ENVIRONMENT` is `github-hosted`. It prints disk and memory, and when less than 30 GB is free it deletes the Xcode versions that are not selected and the simulator runtimes. It installs the stable Rust toolchain with clippy and rustfmt, the `wasm32-wasip2` target and tree-sitter-cli 0.27.3, and checks that `cmake` and `jq` exist. It is safe to run again.

The cache key is `cargo-<part>-<hash of that part's Cargo.lock>`; the `core` key also hashes the Markdown and media lockfiles, because that job builds both guests. These entries hold the downloaded sources and the tree-sitter binary. Among the Mac jobs, only PDFCraft also has a cache of compiled code, described below. The trim-cache steps run only on a private run.

### Windows caches

A pull request can restore cache entries from its own ref and from main, never from another pull request. A Windows entry saved on a PR ref serves only that PR and fills the 10 GB limit, so only main saves. The entries on main are:

- `windows-core`, saved by `windows-cache.yml` on a push to main (about 2.7 GB). The `windows-core` job in `ci.yml` has `shared-key: windows-core` and `save-if: false`, so it restores that entry and saves nothing. `windows-cache.yml` is a separate workflow so that publishing and the main run queue never wait for the build, and `push-base.sh` reads `ci.yml` runs only.
- `windows-extension` has no cache. Its pull request runs compile from scratch every time.
- `windows-publish-deps-<name>`, saved by `publish-windows-extensions` with `cache-targets: false`: the Cargo registry only, an estimated 0.4 GB each until the first version bump measures it. The key changed from `windows-publish-<name>` because `cache-targets` is not part of the key, so the old key would keep restoring a full release target.

### Linux cache

- `linux-core`, saved by `linux-cache.yml` on a push to main. The `linux-core` job in `ci.yml` has `shared-key: linux-core` and `save-if: false`. The size is not measured yet: read it in the log of the first save on main, and trim the `warm` step if it is above 3 GB.

### Saved PDFCraft build

PDFCraft's `extension` job compiles about 700 dependency units, 9.5 minutes on a 10-core Mac and much longer on a hosted runner. On a public run it saves them with `Swatinem/rust-cache`, so the next run with the same dependencies restores them. The other extensions have no saved build. The steps are guarded by `matrix.name == 'pdfcraft'`.

- **What is saved.** The dependencies in `$CI_ROOT/target/ext-pdfcraft` (about 3.3 GB, 0.9 GB with zstd) and the Cargo downloads (`registry/index`, `registry/cache`, `git`) in `$CI_ROOT/cargo-home`. Locally the dependencies-only part was 3316 MB. The estimated entry is about 1.4 GB, and the keep rule allows 2 GB.
- **Downloads.** rust-cache owns them for PDFCraft. The earlier `actions/cache` steps skip the registry and git folders for PDFCraft and save only the tree-sitter binary, under the key `cargo-ext-pdfcraft-tools-<hash of setup-hosted.sh>`. So no download is cached twice.
- **Key.** `v0-rust-pdfcraft-extension-<OS>-<arch>-<hash>`. The hash covers the Rust toolchain version (read after `setup-hosted.sh` installs stable), every `CARGO*`, `RUST*`, `CC`, `CXX`, `CFLAGS` and `CMAKE*` variable in the job env (so `CARGO_PROFILE_DEV_DEBUG`, `CARGO_PROFILE_TEST_DEBUG` and `CARGO_INCREMENTAL`), and `extensions/pdfcraft/Cargo.lock` plus the manifests of the workspace. A new stable Rust or a changed lockfile gives a new key, and the old entry is only a fallback for the downloads and unchanged crates.
- **Target path.** `env.sh` sets `CARGO_HOME` and `CARGO_TARGET_DIR` inside the script, but rust-cache reads the job env. A step writes both to `$GITHUB_ENV` before it. rust-cache joins its target path onto the workspace root (`path.join(root, target)`), so an absolute path would be appended instead of used. The same step passes the target as a path relative to `extensions/pdfcraft`, and the restore log lists the real `ext-pdfcraft` folder.
- **When it saves.** In rust-cache's post step, only when the job succeeded (`cache-on-failure: false`), the exact key missed, and the run is a pull request or a push to `main` (`save-if`). A pull request whose lockfile matches main's restores main's entry as an exact hit and saves nothing.
- **Why it cannot make a check pass on code it did not compile.** Before saving, rust-cache deletes the artifacts of the workspace's own crate (`pdfcraft-margin`), so no saved test binary exists. The path dependencies outside the workspace (`margin-editor`, `margin-editor-protocol`, `vendor/pdfcraft/*`) are restored, but a fresh checkout gives their sources a newer mtime than the saved fingerprints, so Cargo recompiles them. Locally, with the warm target, changing one assertion in `extensions/pdfcraft/app` made the crate rebuild and the test fail. Nothing changes mtimes or Cargo's freshness check.
- **Measured locally.** Cold 9 min 35 s, warm (after removing the workspace crate's artifacts and touching every source file) 1 min 1 s. The measurements of the hosted job are in the pull request that added this.
- **Limit.** The repository's 10 GB cache limit was nearly full with the Windows jobs' `rust-cache` entries saved on PR refs (about 2.2 to 2.7 GB each), which only main now saves (see Windows caches). GitHub evicts the least recently used entries, so a PDFCraft entry can be evicted by a later pull request's Windows run.

### Tests that need a window session, a pasteboard or a GPU

`MARGIN_CI_NO_GUI=1` makes these tests print `skipped: MARGIN_CI_NO_GUI is set` and return without running. Nobody has run them on a hosted runner yet. A later change can unset the variable and see whether they pass.

| Test | What it needs |
|---|---|
| `crates/margin-editor-protocol/src/mach.rs`, `surfaces_travel_over_the_rendezvous` | IOSurfaces and Mach ports |
| `crates/margin-editor-protocol/src/surface.rs`, `creates_a_bgra_surface_of_the_size` | an IOSurface |
| `spikes/surface/src/host/surfaces.rs`, `creates_bgra_pixel_buffer` | an IOSurface |

The other tests that touch these things do not need the gate. The pasteboard tests in `editors/margin-editor` use a test pasteboard, and the windows in `crates/margin` and `tests/extension_contract.rs` are GPUI's test platform. `extension_contract` runs in full on a hosted runner.

## Private mode

While the repository is private, the jobs run on one self-hosted runner: a macOS Apple silicon Mac with the labels `self-hosted`, `macOS`, `ARM64` and `margin`. Jobs run one at a time. The runner runs as a LaunchAgent in the logged-in GUI session, so pasteboard and window tests work, and `buildslot` is installed there, so `ci_run` uses it. A second self-hosted runner needs its own `CI_ROOT` (set it in that runner's `.env`), or the two would share Cargo homes and targets.

Register a runner with `RUNNER_NAME=<name> scripts/ci/install-runner.sh`. Change the repository's visibility only together with this rule: once the repository is public, the workflow already stops using the self-hosted runner, and the runner can be removed.
