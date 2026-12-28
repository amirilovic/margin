#!/usr/bin/env bash
# Linux core gates on a hosted ubuntu-22.04 runner: build, lint and test the root workspace for
# x86_64-unknown-linux-gnu. Run from anywhere:
#
#   scripts/ci/linux-core.sh deps           install the build and session packages (apt)
#   scripts/ci/linux-core.sh product        the product margin: release, no capture feature, and the
#                                           web view helper margin-webview next to it
#   scripts/ci/linux-core.sh check-product  margin's shared libraries (ldd): no GTK, WebKitGTK or
#                                           GStreamer; the helper's: GTK and WebKitGTK
#   scripts/ci/linux-core.sh build          the capture margin (release), the helper and the fake agent, in dist/capture
#   scripts/ci/linux-core.sh check          clippy, then every test inside an X11 session
#   scripts/ci/linux-core.sh pi-download    the app's own install code against the real pinned Pi archive (network)
#   scripts/ci/linux-core.sh warm           clippy, then compile every test without running one (linux-cache.yml)
#
# The workflow builds and uploads the product binary first, then the capture build, then runs
# "check", so the binaries are available early and a failing check still turns the job red. The
# three spikes use macOS frameworks, so they are excluded. rustfmt runs on the Mac only.
# The core links no GTK, WebKitGTK or GStreamer: the web view is the helper binary of
# crates/margin-webview, the one crate that needs their development packages. A build of
# `-p margin` alone, on a machine without them, proves the core does not.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
export CARGO_TERM_COLOR=always
export CARGO_INCREMENTAL=0

SKIP=(--exclude component-spike --exclude surface --exclude webview-spike)

# Libraries a core build must not link. Matched against `ldd` output.
FORBIDDEN='libgtk|libgdk|libwebkit|libjavascriptcore|libsoup|libgstreamer|libgst[a-z]'

PACKAGES=(
  build-essential pkg-config clang cmake jq libssl-dev
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-xkb-dev libxcb-randr0-dev
  libxcb-xinput-dev libvulkan-dev
  # FilmCraft plays and records sound through ALSA (cpal).
  libasound2-dev
  # The headless session (scripts/linux/session.sh) and its screenshot tools.
  sway grim xvfb imagemagick mesa-vulkan-drivers libgl1-mesa-dri dbus-x11
  xdg-desktop-portal xdg-desktop-portal-gtk
  # The web view helper (crates/margin-webview) and the workspace build that includes it.
  libgtk-3-dev libwebkit2gtk-4.1-dev
)

case ${1:-} in
  deps)
    sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${PACKAGES[@]}"
    ;;
  product)
    # What people install: release, no screenshot hook.
    cargo build --locked --release -p margin --bin margin
    cargo build --locked --release -p margin-webview
    ;;
  check-product)
    bin=target/release/margin
    libs=$(ldd "$bin")
    echo "$libs"
    if bad=$(grep -E "$FORBIDDEN" <<< "$libs"); then
      echo "linux-core: $bin links libraries the core must not use:" >&2
      echo "$bad" >&2
      exit 1
    fi
    echo "linux-core: $bin links no GTK, WebKitGTK or GStreamer"
    helper=target/release/margin-webview
    if ! ldd "$helper" | grep -q 'libwebkit2gtk-4.1'; then
      echo "linux-core: $helper does not link WebKitGTK 4.1" >&2
      exit 1
    fi
    echo "linux-core: $helper links WebKitGTK 4.1"
    ;;
  build)
    # With capture: the build the Linux evidence runs on (it adds the screenshot hook). The agent
    # tests start the fake agent and margin-agent-cli, so they are built here too. It overwrites
    # the product binary, which the workflow has uploaded and checked by now, so the artifact is
    # staged in dist/capture.
    # The helper first: it is the smaller build, so its errors show sooner.
    cargo build --locked --release -p margin-webview
    cargo build --locked --release -p margin --bin margin --features capture
    cargo build --locked -p margin-agent-cli
    rm -rf dist/capture
    mkdir -p dist/capture
    cp target/release/margin target/release/margin-webview target/debug/margin-fake-agent dist/capture/
    ;;
  check)
    status=0
    cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings || status=$?
    # The tests that open a window or start a session run under Xvfb, with Mesa's software
    # drivers, as scripts/linux/session.sh sets up.
    scripts/linux/session.sh x11 -- \
      cargo test --locked --no-fail-fast --workspace "${SKIP[@]}" || status=$?
    exit "$status"
    ;;
  pi-download)
    # Downloads pi-linux-x64.tar.gz from the Pi release through the app's install path (production
    # transport, size and sha256 against the pin, unpack, runtime files). No secrets are used.
    cargo test --locked -p margin --lib -- --ignored --nocapture \
      the_pinned_archive_downloads_checks_and_installs_for_real
    ;;
  warm)
    # What linux-cache.yml runs after product and build, so the saved cache holds every
    # artifact of "check". No test runs.
    cargo clippy --locked --workspace "${SKIP[@]}" --all-targets -- -D warnings
    cargo test --locked --no-run --workspace "${SKIP[@]}"
    ;;
  *)
    echo "usage: linux-core.sh deps|product|check-product|build|check|pi-download|warm" >&2
    exit 2
    ;;
esac
