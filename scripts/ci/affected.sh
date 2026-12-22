#!/usr/bin/env bash
# Decide which parts of the repo a change affects.
#
# Input, one of:
#   --base <sha> --head <sha>      paths from `git diff --name-only --no-renames <base> <head>`
#   --before <sha> --after <sha>   a push; like the above, but a missing, all-zero or non-ancestor
#                                  <before> selects everything
#   --paths                        one path per line on stdin (used by the tests)
#
# Output, one JSON object on stdout: {"core":bool,"editor":bool,"extensions":["figcraft",...]}.
# When GITHUB_OUTPUT is set, also writes core=, editor=, extensions= and any= lines to it.
#
# Rules are in scripts/ci/README.md. The first matching rule wins for each path, and the results
# of all paths are combined.
set -euo pipefail

# Works on the repository of the current directory.
cd "$(git rev-parse --show-toplevel)"

usage() {
  echo "usage: affected.sh --base <sha> --head <sha> | --before <sha> --after <sha> | --paths" >&2
  exit 2
}

mode=""
base="" head="" before="" after=""
while [ $# -gt 0 ]; do
  case $1 in
    --base) base=${2:?}; shift 2 ;;
    --head) head=${2:?}; shift 2 ;;
    --before) before=${2-}; shift 2 ;;
    --after) after=${2:?}; shift 2 ;;
    --paths) mode=paths; shift ;;
    *) usage ;;
  esac
done
if [ -z "$mode" ]; then
  if [ -n "$base" ] && [ -n "$head" ]; then mode=range
  elif [ -n "$after" ]; then mode=push
  else usage
  fi
fi

everything=0
core=0
editor=0
all_ext=0
changed_ext=""

# Extension names at the head tree, sorted.
list_extensions() {
  if [ "$mode" = paths ]; then
    for m in extensions/*/margin-extension.json; do
      [ -e "$m" ] && basename "$(dirname "$m")"
    done
  else
    git ls-tree -r --name-only "$1" -- extensions \
      | sed -n 's#^extensions/\([^/]*\)/margin-extension\.json$#\1#p'
  fi | LC_ALL=C sort
}

classify() {
  local p=$1 name
  case $p in
    *.md | designs/*) ;;
    extensions/*/*)
      name=${p#extensions/}
      changed_ext+="${name%%/*}"$'\n'
      ;;
    editors/margin-editor/*) editor=1; all_ext=1 ;;
    crates/margin-editor-protocol/*) core=1; editor=1; all_ext=1 ;;
    # The block model the core and the Markdown extension share by path.
    crates/margin-blocks/*) core=1; changed_ext+="markdown"$'\n' ;;
    crates/margin/* | crates/margin-agent/* | crates/margin-agent-cli/* | spikes/* | vendor/* | Cargo.toml | Cargo.lock) core=1 ;;
    scripts/package-extensions.sh) all_ext=1 ;;
    .github/* | scripts/ci/* | scripts/sweep-build.sh) everything=1 ;;
    *) everything=1 ;;
  esac
}

head_ref=HEAD
case $mode in
  paths) paths=$(cat) ;;
  range)
    head_ref=$head
    paths=$(git diff --name-only --no-renames "$base" "$head")
    ;;
  push)
    head_ref=$after
    if [[ -z $before || $before =~ ^0+$ ]] \
      || ! git cat-file -e "$before^{commit}" 2>/dev/null \
      || ! git merge-base --is-ancestor "$before" "$after" 2>/dev/null; then
      everything=1
      paths=""
    else
      paths=$(git diff --name-only --no-renames "$before" "$after")
    fi
    ;;
esac

while IFS= read -r p; do
  [ -n "$p" ] && classify "$p"
done <<< "$paths"

if [ $everything = 1 ]; then core=1; editor=1; all_ext=1; fi

available=$(list_extensions "$head_ref")
if [ $all_ext = 1 ]; then
  selected=$available
else
  # Changed folders that no longer exist at head drop out by the intersection.
  selected=$(printf '%s' "$changed_ext" | LC_ALL=C sort -u | grep -Fxf <(printf '%s\n' "$available") || true)
fi

exts=$(printf '%s\n' "$selected" | jq -Rnc '[inputs | select(length > 0)]')
tf() { [ "$1" = 1 ] && echo true || echo false; }
json=$(jq -nc --argjson core "$(tf $core)" --argjson editor "$(tf $editor)" --argjson ext "$exts" \
  '{core: $core, editor: $editor, extensions: $ext}')
echo "$json"

if [ -n "${GITHUB_OUTPUT:-}" ]; then
  any=$(jq -r '.core or .editor or (.extensions | length > 0)' <<< "$json")
  {
    echo "core=$(jq -r .core <<< "$json")"
    echo "editor=$(jq -r .editor <<< "$json")"
    echo "extensions=$exts"
    echo "any=$any"
  } >> "$GITHUB_OUTPUT"
fi
