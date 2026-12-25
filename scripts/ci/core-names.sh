#!/usr/bin/env bash
# Fails when core code names a bundled extension or one of its file types, so the core stays free of
# format-specific parts (designs/EXTENSIONS.md). Run from anywhere: scripts/ci/core-names.sh [root]
#
# Words come from extensions/*/margin-extension.json with "bundled": true:
#   names: each id, name, file editor label and component module name. Matched as whole words,
#          also inside identifiers split at "_" and case changes (MarkdownView, markdown_source).
#   editor ids: <id>.<editor id>, matched as written.
#   file types: every selector and language selector (*.md gives md). Matched inside string
#          literals only: the literal equals the type, with or without a leading "." or "*.", or
#          ends in ".<type>".
# Comments count. Core code is every crates/*/src/**/*.rs and crates/*/build.rs.
#
# Exempt: #[cfg(test)] items, files under a tests/ folder, tests.rs, crates/*/fixtures/, the files
# in EXEMPT_FILES below, and regions between "// core-names: allow <reason>" and "// core-names: end"
# (or one line ending in "// core-names: allow <reason>"). An allow comment needs a reason.
#
# Prints "file:line: word" for each hit and exits 1, or one summary line and exits 0.
set -euo pipefail
ROOT=${1:-$(cd "$(dirname "$0")/../.." && pwd)}
cd "$ROOT"

# Files and folders that are exempt as a whole: the screenshot hook (capture.rs, or the capture/
# folder it became) and the fake agent binary.
EXEMPT_FILES="crates/margin/src/capture.rs crates/margin/src/capture/ crates/margin-agent-cli/src/bin/margin-fake-agent.rs"

# The core's text editing component and its media elements keep the generic words "code" and "media".
GENERIC="code media"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

manifests=$(ls extensions/*/margin-extension.json 2>/dev/null || true)
if [ -z "$manifests" ]; then
  echo "core-names: no manifests under extensions/" >&2
  exit 2
fi
# shellcheck disable=SC2086
jq -r '
  select(.bundled == true) as $m |
  ( [$m.id, $m.name, ($m.contributes.fileEditors // [])[].label, (($m.component.modules // {}) | keys[])]
      | .[] | "N\t" + ascii_downcase ),
  ( ($m.contributes.fileEditors // [])[] | "E\t" + ($m.id + "." + .id | ascii_downcase) ),
  ( [($m.contributes.fileEditors // [])[].selector[]?, ($m.contributes.fileTypes // [])[].selector[]?,
     ($m.contributes.languages // [])[].selector[]?]
      | .[] | "T\t" + (ascii_downcase | sub("^\\*"; "") | sub("^\\."; "")) )
' $manifests | LC_ALL=C sort -u | awk -F'\t' -v generic="$GENERIC" '
  BEGIN { n = split(generic, g, " "); for (i = 1; i <= n; i++) skip[g[i]] = 1 }
  $2 != "" && !($1 == "N" && ($2 in skip)) { print }' > "$tmp/rules"

files=$(find crates -type f \( -path 'crates/*/src/*.rs' -o -path 'crates/*/build.rs' \) 2>/dev/null \
  | LC_ALL=C sort \
  | grep -v -e '/tests/' -e '/tests\.rs$' -e '^crates/[^/]*/fixtures/' || true)
for f in $EXEMPT_FILES; do
  case $f in
    */) files=$(printf '%s\n' "$files" | grep -vF "$f" || true) ;;
    *) files=$(printf '%s\n' "$files" | grep -vxF "$f" || true) ;;
  esac
done
printf '%s\n' "$files" | sed '/^$/d' > "$tmp/files"

if [ ! -s "$tmp/files" ]; then
  echo "core-names: ok (0 files, $(wc -l < "$tmp/rules" | tr -d ' ') words)"
  exit 0
fi

# shellcheck disable=SC2046
awk -v summary="$tmp/summary" '
  function isalnum_(c) { return c ~ /^[A-Za-z0-9_]$/ }
  # Lowercase s with a space at each identifier boundary and for every non-alphanumeric character.
  function norm(s,   i, c, p, nx, out) {
    out = " "
    p = ""
    for (i = 1; i <= length(s); i++) {
      c = substr(s, i, 1)
      nx = substr(s, i + 1, 1)
      if (c ~ /[A-Za-z0-9]/) {
        if (c ~ /[A-Z]/ && p ~ /[a-z0-9]/) out = out " "
        else if (c ~ /[A-Z]/ && p ~ /[A-Z]/ && nx ~ /[a-z]/) out = out " "
        out = out tolower(c)
      } else out = out " "
      p = c
    }
    return out " "
  }
  function squeeze(s) { gsub(/ +/, " ", s); return s }
  # Does low contain w with a non-identifier character on both sides?
  function has_word(low, w,   pos, rest, off, b, a) {
    off = 0
    rest = low
    while ((pos = index(rest, w)) > 0) {
      b = (off + pos > 1) ? substr(low, off + pos - 1, 1) : ""
      a = substr(low, off + pos + length(w), 1)
      if (!isalnum_(b) && !isalnum_(a)) return 1
      off += pos
      rest = substr(low, off + 1)
    }
    return 0
  }
  function report(w) { printf "%s:%d: %s\n", FILENAME, FNR, w; bad++ }
  # Code with strings, char literals and line comments removed, for counting braces.
  function brace_text(s) {
    gsub(/"([^"\\]|\\.)*"/, "", s)
    gsub(/\x27[{}]\x27/, "", s)
    sub(/\/\/.*/, "", s)
    return s
  }
  function check_line(line,   low, flat, norms, i, lit, rest, body, t) {
    low = tolower(line)
    flat = low
    gsub(/_/, "", flat)
    norms = ""
    for (i = 1; i <= nn; i++) {
      if (index(flat, nname[i]) == 0 && index(flat, nsq[i]) == 0) continue
      if (norms == "") norms = squeeze(norm(line))
      if (index(norms, " " nsp[i] " ") > 0) report(nname[i])
    }
    for (i = 1; i <= ne; i++)
      if (index(low, ename[i]) > 0 && has_word(low, ename[i])) report(ename[i])
    rest = line
    while (match(rest, /"([^"\\]|\\.)*"/)) {
      body = tolower(substr(rest, RSTART + 1, RLENGTH - 2))
      rest = substr(rest, RSTART + RLENGTH)
      for (i = 1; i <= nt; i++) {
        t = tname[i]
        if (body == t || body == "." t || body == "*." t || \
            (length(body) > length(t) + 1 && substr(body, length(body) - length(t)) == "." t))
          report(t)
      }
    }
  }
  FILENAME == rulesfile {
    split($0, f, "\t")
    if (f[1] == "N") { nn++; nname[nn] = f[2]; nsp[nn] = squeeze(norm(f[2])); sub(/^ /, "", nsp[nn]); sub(/ $/, "", nsp[nn]); nsq[nn] = f[2]; gsub(/ /, "", nsq[nn]) }
    else if (f[1] == "E") { ne++; ename[ne] = f[2] }
    else if (f[1] == "T") { nt++; tname[nt] = f[2] }
    next
  }
  FNR == 1 { nfiles++; pending = 0; aindent = 0; region = 0; whole = 0 }
  whole { next }
  {
    line = $0
    if (index(line, "// core-names: end") > 0 && line ~ /^[ \t]*\/\/ core-names: end/) { region = 0; next }
    p = index(line, "// core-names: allow")
    if (p > 0 && !pending) {
      reason = substr(line, p + length("// core-names: allow"))
      gsub(/^[ \t]+|[ \t]+$/, "", reason)
      if (reason == "") report("core-names allow comment without a reason")
      if (substr(line, 1, p - 1) ~ /^[ \t]*$/) region = 1
      next
    }
    if (region) next
    if (line ~ /^[ \t]*#!\[cfg\(test\)\]/) { whole = 1; next }
    if (pending == 0 && (index(line, "#[cfg(test)]") > 0 || index(line, "#[cfg(all(test") > 0)) {
      match(line, /^[ \t]*/)
      aindent = RLENGTH
      pending = 1
      next
    }
    if (pending == 1) {
      # Attribute lines and the item header. rustfmt puts the closing brace of a block item at the
      # indent of the attribute, so the item ends there. Braces in strings are not counted.
      bt = brace_text(line)
      o = gsub(/\{/, "{", bt); c = gsub(/\}/, "}", bt)
      if (o > 0 && o == c) pending = 0
      else if (o > 0) pending = 2
      else if (index(bt, ";") > 0) pending = 0
      next
    }
    if (pending == 2) {
      match(line, /^[ \t]*/)
      if (RLENGTH == aindent && substr(line, RLENGTH + 1) ~ /^\}[ \t]*$/) pending = 0
      next
    }
    check_line(line)
  }
  END {
    if (bad > 0) { printf "core-names: %d hit(s) in core code. Rename in general terms, move to a test, or mark the region with \"// core-names: allow <reason>\".\n", bad > "/dev/stderr"; exit 1 }
    printf "core-names: ok (%d files, %d words)\n", nfiles, nn + ne + nt
  }
' rulesfile="$tmp/rules" "$tmp/rules" $(cat "$tmp/files")
