#!/usr/bin/env bash
# The checks before anything is built: the tag, the version, the commit and the `ci` check run.
# On failure it prints one line, `gate: <reason>`, and exits 1.
#
# Environment:
#   GITHUB_REF_NAME, GITHUB_REF, GITHUB_SHA, GITHUB_REPOSITORY   set by GitHub Actions
#   GH_TOKEN                 for `gh api` (needs checks: read)
#   GATE_MODE                tag (default): a v<version> tag. branch: a dispatch from main, where
#                            the tag and version checks are skipped.
#   GATE_REPO                the checkout to read (default: this repository; tests use a scratch one)
#   MAIN_REF                 the ref the commit must be on (default origin/main)
#   GATE_POLL_SECONDS        wait between looks at a ci run that is not finished (default 30)
#   GATE_TIMEOUT_SECONDS     longest wait for it (default 5400)
#   GITHUB_OUTPUT            when set, receives version=<version>
#
# A ci run that is queued or in progress is waited for. One that failed, was cancelled, or is
# missing fails the gate.
set -euo pipefail
ROOT=${GATE_REPO:-$(cd "$(dirname "$0")/../.." && pwd)}
die() {
  echo "gate: $*" >&2
  exit 1
}
MODE=${GATE_MODE:-tag}
SHA=${GITHUB_SHA:?GITHUB_SHA is not set}
MAIN_REF=${MAIN_REF:-origin/main}
POLL=${GATE_POLL_SECONDS:-30}
TIMEOUT=${GATE_TIMEOUT_SECONDS:-5400}

VERSION=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "margin") | .version')
[ -n "$VERSION" ] || die "cannot read the margin version from Cargo.toml"

case $MODE in
  tag)
    TAG=${GITHUB_REF_NAME:?GITHUB_REF_NAME is not set}
    [[ $TAG =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "the tag \"$TAG\" is not v<version>, for example v0.1.0"
    [ "${TAG#v}" = "$VERSION" ] || die "the tag $TAG does not match version $VERSION in Cargo.toml"
    ;;
  branch)
    [ "${GITHUB_REF:-}" = refs/heads/main ] || die "a run from ${GITHUB_REF:-an unknown ref} is refused; only refs/heads/main may run"
    ;;
  *) die "GATE_MODE is tag or branch, not \"$MODE\"" ;;
esac

git -C "$ROOT" merge-base --is-ancestor "$SHA" "$MAIN_REF" 2>/dev/null || die "commit $SHA is not on main"

REPO=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
waited=0
while :; do
  reply=$(gh api "repos/$REPO/commits/$SHA/check-runs?check_name=ci") || die "cannot read the check runs of $SHA"
  # The newest run named ci, as "<status> <conclusion>".
  run=$(jq -r '[.check_runs[]? | select(.name == "ci")] | sort_by(.id) | last // empty | "\(.status) \(.conclusion // "none")"' <<< "$reply")
  [ -n "$run" ] || die "commit $SHA has no ci check run"
  status=${run% *}
  conclusion=${run#* }
  if [ "$status" = completed ]; then
    [ "$conclusion" = success ] || die "the ci check run of $SHA ended with $conclusion, not success"
    break
  fi
  [ "$waited" -lt "$TIMEOUT" ] || die "the ci check run of $SHA is still $status after ${TIMEOUT}s"
  echo "gate: ci is $status on $SHA, waiting ${POLL}s" >&2
  sleep "$POLL"
  waited=$((waited + POLL))
done

echo "gate: ok, version $VERSION, commit $SHA is on main and ci passed"
if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "version=$VERSION" >> "$GITHUB_OUTPUT"; fi
