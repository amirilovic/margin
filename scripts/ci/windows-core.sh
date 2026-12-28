#!/usr/bin/env bash
# Windows core gates on a hosted Windows runner (git bash): build, lint and test the root
# workspace for x86_64-pc-windows-msvc. Run from anywhere:
#
#   scripts/ci/windows-core.sh product        the product margin.exe: release, no capture feature
#   scripts/ci/windows-core.sh check-product  its imports and subsystem (windows-binary-check.sh)
#   scripts/ci/windows-core.sh zip            pack the product exe with package-windows.sh and an
#                                             empty catalog, then unpack it as the updater does
#                                             and run the unpacked margin.exe --version
#   scripts/ci/windows-core.sh build          the capture margin.exe (release) and the fake agent, in dist/capture
#   scripts/ci/windows-core.sh check          clippy, then every test (a failure does not stop the rest)
#   scripts/ci/windows-core.sh warm           clippy, then compile every test without running one (windows-cache.yml)
#
# The workflow builds and uploads the product exe first, then the capture build, then runs
# "check", so the binaries are available early and a failing check still turns the job red. The three spikes use macOS
# frameworks, so they are excluded. rustfmt runs on the Mac only.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0

SKIP=(--exclude component-spike --exclude surface --exclude webview-spike)

case ${1:-} in
  product)
    # What people install: release, no console, no screenshot hook. The C runtime is linked
    # statically (.cargo/config.toml).
    cargo build --locked --release -p margin --bin margin
    ;;
  check-product)
    scripts/ci/windows-binary-check.sh --gui target/release/margin.exe
    ;;
  zip)
    # The release zip from the product exe. The catalog is empty here: the release job packs the
    # real one, and this step only proves the format. package-windows.sh fails on its own when
    # the file is not a zip or lacks the program or the catalog.
    work=${RUNNER_TEMP:-$ROOT/dist}/windows-zip
    rm -rf -- "${work:?}"
    mkdir -p "$work/catalog" "$work/dist" "$work/unpacked"
    printf '{"extensions":[]}\n' >"$work/catalog/index.json"
    PROFILE=release CATALOG_DIR="$work/catalog" DIST="$work/dist" scripts/package-windows.sh
    zip=$(ls "$work"/dist/Margin-*-windows-x64.zip)
    ls -l "$zip"
    # The updater (crates/margin/src/update/windows.rs) unpacks with System32 tar.exe -xf.
    tar_exe=$(cygpath -u "$SYSTEMROOT")/System32/tar.exe
    "$tar_exe" -xf "$(cygpath -w "$zip")" -C "$(cygpath -w "$work/unpacked")"
    version=$("$work/unpacked/Margin/margin.exe" --version | tr -d '\r')
    want=$(cargo metadata --no-deps --format-version 1 |
      jq -r '.packages[] | select(.name == "margin") | .version' | tr -d '\r')
    echo "windows-core: the unpacked app says: $version"
    [ "${version##* }" = "$want" ] || {
      echo "windows-core: the unpacked margin.exe says $version, expected $want" >&2
      exit 1
    }
    ;;
  build)
    # With capture: the build the Windows VM checks run (it adds the screenshot hook). The agent
    # tests start the fake agent and margin-agent-cli, so they are built here too.
    # A release build, so the speeds on the VM are the product's (an unoptimized build compiles
    # the Mermaid and HTML modules many times slower). It overwrites the product exe, which the
    # workflow has uploaded and checked by now, so the artifact is staged in dist/capture.
    cargo build --locked --release -p margin --bin margin --features capture
    cargo build --locked -p margin-agent-cli
    rm -rf dist/capture
    mkdir -p dist/capture
    cp target/release/margin.exe target/release/margin.pdb target/debug/margin-fake-agent.exe dist/capture/
    ;;
  check)
    status=0
    cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings || status=$?
    cargo test --locked --no-fail-fast --workspace "${SKIP[@]}" || status=$?
    exit "$status"
    ;;
  warm)
    # What windows-cache.yml runs after product and build, so the saved cache holds every
    # artifact of "check". No test runs.
    cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings
    cargo test --locked --no-run --workspace "${SKIP[@]}"
    ;;
  *)
    echo "usage: windows-core.sh product|check-product|build|check|warm" >&2
    exit 2
    ;;
esac
