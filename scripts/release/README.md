# Release scripts

Pushing a tag `v<version>` runs `.github/workflows/release.yml`. It builds `Margin.app` for macOS on Apple silicon, signs it with the Developer ID certificate and the hardened runtime, notarizes and staples it, and creates a draft GitHub release with `Margin-<version>-macos-arm64.zip` and its `.sha256`. It also builds `Margin-<version>-windows-x64.zip`, which is not signed, and attaches it with its `.sha256`. It builds `Margin-<version>-linux-x64.AppImage` the same way, also unsigned. The notes have one install section per platform. The workflow never publishes. A person publishes the draft.

## What triggers it

- A push of a tag that starts with `v`. The tag must be `v<version>`, where `<version>` is the version of the `margin` package in `Cargo.toml`. The tagged commit must be on `main` and have a `ci` check run that succeeded. The `ci` check run is required for a tag push only. If the commit's `ci` workflow is still running, the gate waits for it.
- A manual run (`workflow_dispatch`) from `main`, with one of two modes. `check-secrets` runs only `check-secrets.sh` on a Mac, in about a minute. `dry-run` runs the gate, the build, signing and notarization, and keeps the zip as an artifact for 3 days. It creates no release. Its gate does not look at `ci`. The `ci` job needs every other job, so its check run appears about 2 hours after a push to `main`, and `main` moves with every merge. A dry run publishes nothing and runs `main`'s own workflow, so the check protects nothing there.

A manual run from any other ref does nothing: every job's `if` requires `refs/heads/main` for a dispatch. The workflow has no `pull_request` trigger, so pull requests never see the secrets. Local builds and pull requests keep the ad hoc signature of `scripts/bundle.sh`.

## Jobs

| Job | Runs on | What it does |
|---|---|---|
| `gate` | Linux | `gate.sh`: the tag, the version, the commit on `main`, the `ci` check run (tag pushes only. A dry run checks the ref and the commit and skips `ci`). Skipped for the `check-secrets` mode. |
| `check-secrets` | macOS | `check-secrets.sh` and nothing else. Only for the `check-secrets` mode. |
| `update-key` | Linux, `environment: release` | `sign.sh check <key id>`: the `UPDATE_SIGNING_KEY` secret is an Ed25519 key that matches the public key file. Runs for a tag and for both dispatch modes, so a bad key fails in a minute. |
| `build` | macOS, `environment: release`, needs `gate` and `update-key` | `check-secrets.sh`, `setup-hosted.sh`, `keychain.sh setup`, packs the bundled extensions, `PROFILE=release scripts/bundle.sh` with the identity and `MARGIN_RELEASE_BUILD=1`, `notarize.sh`, uploads the zip and the `.sha256` as an artifact. A final step with `if: always()` runs `keychain.sh cleanup`. |
| `windows` | Windows, no environment, no secret, `contents: read` and `actions: read`, needs `gate`, `update-key` and `build` | Downloads the `margin-bundled-catalog` artifact that `build` uploads, builds the product `margin.exe` with `MARGIN_RELEASE_BUILD=1` (`windows-core.sh product` and `check-product`), runs `scripts/package-windows.sh`, writes the `.sha256` and uploads `margin-release-windows-x64`. Runs for a tag and for the `dry-run` dispatch. |
| `linux` | Linux (`ubuntu-22.04`, so the binary needs no glibc newer than 2.35), no environment, no secret, `contents: read` and `actions: read`, needs `gate` and `update-key` | `linux-core.sh deps`, `scripts/package-linux.sh` (builds `margin` and `margin-webview`, packs the bundled extensions, writes the AppImage and its `.sha256`), `linux-binary-check.sh` on the AppImage, and uploads `margin-release-linux-x64`. It does not set `MARGIN_RELEASE_BUILD`, so the Linux build makes no update request. Runs for a tag and for the `dry-run` dispatch. |
| `release` | Linux, `environment: release`, `contents: write`, tag pushes only, needs `gate`, `build`, `windows` and `linux` | `create.sh`: downloads every `margin-release-*` artifact and runs `gh release create <tag> --draft --verify-tag --generate-notes` with each platform's zip and `.sha256` file, in the order of `platforms`, and the notes from `notes.sh`. Then it reads the draft's notes, runs `manifest.sh` and `sign.sh sign`, and uploads `margin-update.json` with `gh release upload` as its last step. |

Top-level permissions are `contents: read`. Only `release` can write contents. The concurrency group is `release-<ref>` and never cancels a running release.

## Scripts

- `gate.sh` prints `gate: <reason>` and exits 1 when the tag is not `v<version>`, the version differs from `Cargo.toml`, the commit is not an ancestor of `origin/main`, or, for a tag, the newest `ci` check run on the commit failed or was cancelled. A check run that is queued or in progress is waited for (`GATE_POLL_SECONDS`, `GATE_TIMEOUT_SECONDS`). A commit with no `ci` check run is waited for while its `ci` workflow run is queued, waiting, pending, requested or in progress, and fails with `has no ci check run; tag a commit whose ci ran` when there is no such run or it ended without one. A dry run (`GATE_MODE=branch`) fails for a ref other than `refs/heads/main` or a commit not on `main`, then passes without calling `gh`.
- `check-secrets.sh [--certificate-only]` checks the five secrets, or only the two certificate secrets with the flag (the extension publish job has no others), and prints `check-secrets: <SECRET>: <reason>` for every problem. On macOS it also imports the certificate into a temporary keychain and calls `notarytool history` once, so Apple confirms the API key. It never prints a value or decoded content.
- `keychain.sh setup|cleanup` makes and removes a temporary keychain for the identity. It does not depend on the app, so the extension signing can use it.
- `notarize.sh <app>` submits the app, waits up to 45 minutes, and always reads `notarytool log`. On anything but `Accepted` it prints Apple's issues (message and path) and exits 1. On `Accepted` it prints warnings, staples, validates, runs `spctl`, and writes the zip and `.sha256` again after stapling.
- `notes.sh <version> <folder>` writes the notes and `create.sh <folder>` creates the draft. Both read `platforms`. `create.sh` exits 1 with one line when a platform's zip or `.sha256` is missing or found twice, and makes no `gh release` call.
- `manifest.sh <folder> <version> <notes file>` prints the inner update manifest as compact JSON: `version`, `notes` (cut at 4000 characters), `release_url`, and for each platform in `platforms` the `url`, `size` and `sha256` of its zip. It reads the size and hash from the zip and fails when the `.sha256` file says another hash.
- `sign.sh check <key id>` and `sign.sh sign <inner file> <key id>` check `UPDATE_SIGNING_KEY` and sign the inner manifest. See "The update manifest".
- `lib.sh` holds what the scripts share.

Test them with `scripts/ci/release-test.sh`. It uses stubs and fake values and never touches a real secret or Apple.

## Platforms

`platforms` lists the platforms, one per line, with tabs between the id, the asset name (`{version}` is replaced by the version) and the label. Lines that start with `#` are comments. `install-<id>.md` next to it holds the install text of each platform, with `{file}` replaced by the asset name. `RELEASE_PLATFORMS` names another list, which the tests use.

To add a platform:

1. Add a line to `platforms`.
2. Write `install-<id>.md`.
3. Add a build job to `release.yml` that uploads `margin-release-<id>` with the asset and its `.sha256` (`<hash>  <name>`), and add the job to `needs` of `release`.

Linux has no code signing. `margin-update.json` lists the `linux-x64` AppImage because `manifest.sh` lists every platform, but Margin on Linux does not check for updates and ignores the entry. Its install text, `install-linux-x64.md`, carries the runtime packages and the sandbox setup.

Windows has no code signing and no installer. SmartScreen warns about an unknown publisher, and the install text and the README say so.

## Secrets

All five are secrets of the `release` environment. They appear only in step-level `env` of the macOS jobs. The one exception is the `publish-extensions` job in `ci.yml`, which names `DEVELOPER_ID_P12` and `DEVELOPER_ID_P12_PASSWORD` in step-level `env` to sign the extension executables (see "Signing the macOS executables" in `scripts/ci/README.md`). `ci.yml` never names the notary secrets. `release-test.sh` and `workflow-test.sh` check both.

| Secret | Contents | Accepted forms |
|---|---|---|
| `DEVELOPER_ID_P12` | The "Developer ID Application" certificate and its private key for team `XL5W32NQ9P`, as a `.p12` file | base64 of the file, with or without line breaks |
| `DEVELOPER_ID_P12_PASSWORD` | The password of that file | plain text |
| `NOTARY_KEY_ID` | The App Store Connect API key id | 10 upper-case letters or digits |
| `NOTARY_ISSUER_ID` | The issuer id | a UUID |
| `NOTARY_KEY_P8` | The API key (`AuthKey_<id>.p8`, an EC P-256 key) | the PEM text with its line breaks, or base64 of the file |

A 401 from Apple means the key id, the issuer id and the `.p8` do not belong together. Apple does not say which one is wrong. A 403 means the key's role cannot notarize.

The scripts write decoded values only into files under `$RUNNER_TEMP` (a `mktemp -d` when run locally) with mode 0600, and delete them on exit. `keychain.sh cleanup` deletes the keychain and the rest. No script turns on `set -x`, and none uses `::add-mask::` with a secret value. The temporary keychain password and the re-encoded p12 are random throwaway values and appear on a command line, because `security` has no other way to take them.

## The update manifest

The last asset of a release is `margin-update.json`. Margin downloads it from `releases/latest/download/margin-update.json`, checks the signature with a public key built into the app, and tells the user when a newer version is out. It is a JSON object with `format`, `key` (the key id), `signature` (base64) and `manifest` (the inner manifest as a string, the exact bytes that were signed). The inner manifest has the version, the notes, the release page and the URL, size and sha256 of each platform's zip. `crates/margin/tests/fixtures/update/README.md` shows how the fixture is made, and `release-test.sh` checks that `sign.sh` reproduces it byte for byte.

The `release` job writes it after `create.sh`, because the file is only valid once the draft and its assets exist. The notes are the draft's body from `## What changed` on, so they include GitHub's generated list. Editing the notes of the draft later does not change the manifest. To change the notes in the manifest, make and upload a new `margin-update.json` by hand with `manifest.sh` and `sign.sh`, replacing the old asset with `gh release upload --clobber`.

Release builds are compiled with `MARGIN_RELEASE_BUILD=1`, which turns the update check on. A build without it checks only when `MARGIN_UPDATE_URL` is set.

### The signing key

`UPDATE_SIGNING_KEY` is a secret of the `release` environment. It holds an Ed25519 private key as PEM text or base64 of the PEM file. It appears only in the step `env` of `update-key` and `release`, never in `ci.yml`, and `release-test.sh` checks both. The public half is `crates/margin/update-keys/<id>.pub`, and `crates/margin/src/update/keys.rs` lists it. The id the workflow signs with is `UPDATE_KEY_ID` at the top of `release.yml`.

`sign.sh check` exits 1 with one line, `sign: UPDATE_SIGNING_KEY: <reason>`, when the secret is empty, is not a PEM or base64 of one, is not an Ed25519 key, or does not match the public key file. It never prints the key. `sign.sh` writes the decoded key only under `$RUNNER_TEMP`, with mode 0600, and deletes it on exit. `KEY_FILE` names a PEM file to use instead of the secret, for tests.

To make a key, in a private folder and with the private key never printed:

```sh
umask 077
dir=$(mktemp -d)
openssl genpkey -algorithm ed25519 -out "$dir/key.pem"
openssl pkey -in "$dir/key.pem" -pubout -out crates/margin/update-keys/<id>.pub
gh secret set UPDATE_SIGNING_KEY --env release < "$dir/key.pem"
rm -rf "$dir"
```

The maintainer keeps the private key offline.

### Rotating the key

Installed copies of Margin trust only the keys built into them, so a new key has to ship in an app version before it signs anything.

1. Make the new key and add its public file `crates/margin/update-keys/<new id>.pub`. Add it to the list in `keys.rs`, next to the old one. Release that version, still signed with the old key.
2. Once users have it, set `UPDATE_SIGNING_KEY` to the new private key and change `UPDATE_KEY_ID` in `release.yml` to the new id.
3. After the old key no longer needs to verify any release, remove it from `keys.rs` in a later version.

## Entitlements

`crates/margin/macos/Margin.entitlements` is used when the hardened runtime is on. It holds `com.apple.security.cs.allow-jit` and `com.apple.security.cs.allow-unsigned-executable-memory`. The test is a build with `HARDENED_RUNTIME=1` (an ad hoc signature), a temporary `MARGIN_HOME` and sample files: open a Markdown, a Rust, an HTML, an image, a sound and a video file, send a message to `margin-fake-agent`, run `margin extensions install figcraft` and open a `.figcraft` file.

- With both entitlements every step worked.
- With only `allow-jit`, opening a Markdown file made Margin exit while wasmtime ran the Markdown component. macOS reported `EXC_BAD_ACCESS` with `SIGKILL (Code Signature Invalid)`. So `allow-unsigned-executable-memory` is needed.
- `allow-jit` is kept but not yet proven. The runs without it (`allow-unsigned-executable-memory` alone, and no entitlements) got no answer from Margin, but the window session stopped answering for every build soon after, including a plain ad hoc build, so those runs show nothing. Repeat them in a logged-in terminal before relying on this entitlement, and remove it if Markdown, code and media files open without it.

The need comes from wasmtime, which compiles WebAssembly components (Markdown, code, media) to machine code in memory and also loads the cached `.cwasm` files that way. Add an entitlement only after a run with it removed fails.

## Running the hardened build locally

```sh
HARDENED_RUNTIME=1 scripts/bundle.sh
codesign -dv --entitlements - dist/Margin.app
```

This signs ad hoc with the hardened runtime and the entitlements, takes no timestamp and needs no certificate. Open the app with a temporary `MARGIN_HOME` and the sample files, as above. `scripts/bundle.sh` with no variables stays as before: an ad hoc signature and no runtime flag.

To sign with a certificate, set `SIGN_IDENTITY` to its SHA-1 hash or name and `SIGN_KEYCHAIN` to the keychain that holds it. `bundle.sh` then turns on the hardened runtime and `--timestamp`, signs every Mach-O other than the main executable first, then the main executable, then the app, and runs `codesign --verify --strict --deep`. Sign last: a change to a file in the bundle after signing breaks the signature. Stapling does not.

## What is not tested before a release

Pull requests cannot read the secrets, so the real certificate, Apple's notary service and the timestamp server are first used by a run after merge. Start with the `check-secrets` dispatch, then the `dry-run` dispatch, then a tag.

## Updates and permissions

Margin installs an update by replacing `Margin.app` with the new app, which has the same bundle id and Developer ID team id. The designated requirement of both is the bundle id plus the team id, so macOS keeps the permissions the person granted. Margin downloads the archive with `curl`, which does not set `com.apple.quarantine`, so Gatekeeper does not assess the new app again. The new app is still signed and notarized.

Record for a release artifact: the output of `codesign -d -r- Margin.app`, and `xattr` on a file downloaded with Margin's curl showing no `com.apple.quarantine`. This is pending until a `release.yml` run produces a signed artifact.

On Windows Margin installs an update by renaming `Margin\` to `.Margin-<old>-previous` and moving the new `Margin\` from `.Margin-<version>-update` in its place, from a copy of the new `margin.exe` in the support folder's `updates\` folder. The `catalog\` folder next to `Margin\` stays as it is. Margin downloads the archive with the catalog's `curl.exe` and unpacks it with `System32\tar.exe`, so the files carry no Mark of the Web and SmartScreen does not ask again. The sha256 against the signed manifest is the only check, because the Windows build is not code signed. A folder Margin cannot write to, such as `C:\Program Files\Margin`, gets no download; the banner links to the release page.
