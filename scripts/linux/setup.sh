#!/usr/bin/env bash
# Installs the packages in packages.txt with apt and the Rust toolchain. Safe to run twice: the
# second run finds everything present and changes nothing.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)

SUDO=""
[ "$(id -u)" = 0 ] || SUDO="sudo"

mapfile -t WANTED < <(sed -e 's/#.*//' -e 's/[[:space:]]//g' -e '/^$/d' "$HERE/packages.txt")

missing=()
for pkg in "${WANTED[@]}"; do
  status=$(dpkg-query -W -f='${Status}' "$pkg" 2> /dev/null || true)
  if [ "$status" != "install ok installed" ]; then
    missing+=("$pkg")
  fi
done

if [ "${#missing[@]}" -gt 0 ]; then
  echo "setup: installing ${#missing[@]} packages: ${missing[*]}"
  $SUDO env DEBIAN_FRONTEND=noninteractive apt-get update -qq
  # The ubuntu-22.04 runner image ships libunwind-14-dev, which conflicts with the libunwind-dev
  # that libgstreamer1.0-dev needs. Remove it first; nothing here uses it.
  if [ "$(dpkg-query -W -f='${Status}' libunwind-14-dev 2> /dev/null || true)" = "install ok installed" ]; then
    echo "setup: removing libunwind-14-dev, which conflicts with libunwind-dev"
    $SUDO env DEBIAN_FRONTEND=noninteractive apt-get remove -y libunwind-14-dev
  fi
  $SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${missing[@]}"
else
  echo "setup: all ${#WANTED[@]} packages already installed"
fi

# Rust: the toolchain named in rust-toolchain.toml, or stable when the repo has none.
if ! command -v rustup > /dev/null 2>&1; then
  echo "setup: installing rustup"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi

cd "$ROOT"
if [ -f rust-toolchain.toml ] || [ -f rust-toolchain ]; then
  channel=$(rustup show active-toolchain 2> /dev/null | awk 'NR==1 {print $1}' || true)
  if [ -z "$channel" ]; then
    echo "setup: installing the toolchain from rust-toolchain.toml"
    rustup toolchain install --profile minimal
  else
    echo "setup: toolchain $channel already installed"
  fi
else
  if [[ $(rustup toolchain list) == stable* || $(rustup toolchain list) == *$'\nstable'* ]]; then
    echo "setup: stable toolchain already installed"
  else
    echo "setup: installing stable"
    rustup toolchain install stable --profile minimal
  fi
  rustup default stable > /dev/null 2>&1 || true
fi
rustc --version
cargo --version
