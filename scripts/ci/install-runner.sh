#!/usr/bin/env bash
# Install the self-hosted GitHub Actions runner for this repo on this Mac. Safe to run again:
# each step is skipped when it is already done.
#
# Usage: RUNNER_NAME=<name> scripts/ci/install-runner.sh
#
# The runner runs as a LaunchAgent in the logged-in user's GUI session, so tests that need
# NSPasteboard or windows work. The user must be logged in on the console.
set -euo pipefail

REPO=${REPO:-amirilovic/margin}
DIR=${RUNNER_DIR:-$HOME/actions-runner/margin}
NAME=${RUNNER_NAME:?set RUNNER_NAME to the name this runner shows in GitHub}
LABELS=${RUNNER_LABELS:-margin}

mkdir -p "$DIR"
cd "$DIR"

if [ ! -x ./config.sh ]; then
  version=$(gh api repos/actions/runner/releases/latest --jq .tag_name | sed 's/^v//')
  archive=actions-runner-osx-arm64-$version.tar.gz
  curl -fsSL -o "$archive" "https://github.com/actions/runner/releases/download/v$version/$archive"
  tar xzf "$archive"
  rm -f "$archive"
fi

if [ ! -f .runner ]; then
  token=$(gh api -X POST "repos/$REPO/actions/runners/registration-token" --jq .token)
  ./config.sh --unattended --url "https://github.com/$REPO" --token "$token" \
    --name "$NAME" --labels "$LABELS" --work _work --replace
fi

# The tree-sitter CLI that extensions/*/build.sh uses to build grammars to wasm. It needs cmake,
# which is installed with Homebrew and not here.
TS_VERSION=0.27.3
have=$("$HOME/.local/bin/tree-sitter" --version 2>/dev/null || true)
if [[ $have != "tree-sitter $TS_VERSION"* ]]; then
  cargo install tree-sitter-cli --version "$TS_VERSION" --locked --root "$HOME/.local"
fi

# The service reads this file for its PATH.
cat > .path <<PATHS
$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin
PATHS

# svc.sh install writes ~/Library/LaunchAgents/actions.runner.<repo>.<name>.plist.
if ! ls "$HOME"/Library/LaunchAgents/actions.runner.*."$NAME".plist > /dev/null 2>&1; then
  ./svc.sh install
fi
status=$(./svc.sh status 2>&1 || true)
if [[ $status != *"Started:"* ]]; then
  ./svc.sh start
fi
./svc.sh status
