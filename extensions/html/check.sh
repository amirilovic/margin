#!/usr/bin/env bash
# The gates for this extension: its tests under node, and every file the manifest names under
# contributes.languages exists. --no-grammars (or SKIP_GRAMMARS=1) skips the .wasm files. Run by
# scripts/ci/extension.sh.
set -euo pipefail
cd "$(dirname "$0")"
skip=${SKIP_GRAMMARS:-0}
[ "${1:-}" = --no-grammars ] && skip=1
node --test ./*.test.js
command -v jq >/dev/null || { echo "check.sh: needs jq" >&2; exit 1; }
jq -e '.exporter.module == "export.wasm" and .exporter.world == "margin:ext/exporter@0.1.0"
  and (.permissions | index("files.read-sibling"))
  and ([.contributes.fileEditors[0].exports[].id] == ["html", "pdf"])' margin-extension.json >/dev/null \
  || { echo "check.sh: the manifest needs the exporter, files.read-sibling and the html and pdf formats" >&2; exit 1; }
bad=0
while IFS=$'\t' read -r id kind file; do
  [ -n "$file" ] || continue
  if [ "$kind" = grammar ] && [ "$skip" = 1 ]; then continue; fi
  if [ ! -f "$file" ]; then
    echo "check.sh: language $id names $kind $file, which is missing" >&2
    bad=1
  fi
done < <(jq -r '(.contributes.languages // [])[] | .id as $id
  | (["grammar","highlights","injections","locals"][] as $k | select(.[$k]) | [$id, $k, .[$k]] | @tsv)' margin-extension.json)
[ $bad = 0 ] || exit 1
echo "check.sh: language files present"
