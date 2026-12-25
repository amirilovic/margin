#!/usr/bin/env bash
# Print the commit a push run on main compares its head with.
#
# Usage: push-base.sh --after <sha>
#
# Lists the successful push runs of ci.yml on main, newest first, and prints the head_sha of the
# first one that is not <sha>, is in the clone and is a proper ancestor of <sha>. Feed the output
# to `affected.sh --before`. A run that GitHub replaced while it waited, or that was cancelled,
# never tested its changes, so the next run tests everything since the last run that passed.
#
# On any failure (the API call fails, the list is empty, no head qualifies) it prints nothing,
# writes one "push-base: ..." line to stderr and exits 0. An empty base makes affected.sh run
# everything. It never falls back to github.event.before.
#
# Environment:
#   GITHUB_REPOSITORY   owner/name, for the API call
#   GH_TOKEN            token for gh
#   PUSH_BASE_RUNS      replaces the `gh api` call (used by the tests). A command whose stdout is
#                       the JSON of the runs list: {"workflow_runs":[{"head_sha":...,"conclusion":...}]}
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

after=""
while [ $# -gt 0 ]; do
  case $1 in
    --after) after=${2:-}; break ;;
    *) echo "usage: push-base.sh --after <sha>" >&2; exit 2 ;;
  esac
done
[ -n "$after" ] || { echo "usage: push-base.sh --after <sha>" >&2; exit 2; }

none() { echo "push-base: $1, so everything runs" >&2; exit 0; }

if [ -n "${PUSH_BASE_RUNS:-}" ]; then
  runs=$($PUSH_BASE_RUNS) || none "the runs list command failed"
else
  [ -n "${GITHUB_REPOSITORY:-}" ] || none "GITHUB_REPOSITORY is not set"
  runs=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=100") \
    || none "the runs API call failed"
fi

heads=$(jq -r '.workflow_runs[]? | select(.conclusion == "success") | .head_sha' <<< "$runs" 2>/dev/null) \
  || none "the runs list is not valid JSON"
[ -n "$heads" ] || none "there is no successful main run"

while IFS= read -r sha; do
  [ "$sha" != "$after" ] || continue
  git cat-file -e "$sha^{commit}" 2>/dev/null || continue
  git merge-base --is-ancestor "$sha" "$after" 2>/dev/null || continue
  echo "$sha"
  exit 0
done <<< "$heads"
none "no successful main run is an ancestor of $after"
