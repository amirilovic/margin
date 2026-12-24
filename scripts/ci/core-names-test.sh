#!/usr/bin/env bash
# Tests for core-names.sh on temporary trees. Run from anywhere: scripts/ci/core-names-test.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
CHECK=$ROOT/scripts/ci/core-names.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

pass=0
fail=0

# A tree with three bundled extensions and one that is not bundled.
new_tree() {
  rm -rf "$tmp/t"
  mkdir -p "$tmp/t/extensions/markdown" "$tmp/t/extensions/media" "$tmp/t/extensions/html" "$tmp/t/extensions/other" \
    "$tmp/t/crates/core/src" "$tmp/t/crates/core/tests" "$tmp/t/crates/core/fixtures" \
    "$tmp/t/crates/margin/src" "$tmp/t/crates/margin-agent-cli/src/bin"
  cat > "$tmp/t/extensions/markdown/margin-extension.json" <<'JSON'
{"id":"markdown","name":"Markdown","bundled":true,
 "contributes":{"fileEditors":[{"id":"editor","label":"Markdown","selector":["*.md","*.markdown"]}],
  "fileTypes":[{"selector":["*.md"]}]},
 "component":{"module":"m.wasm","modules":{"mermaid":{"module":"x.wasm"}}}}
JSON
  cat > "$tmp/t/extensions/media/margin-extension.json" <<'JSON'
{"id":"media","name":"Media preview","bundled":true,
 "contributes":{"fileEditors":[{"id":"viewer","label":"Media preview","selector":["*.png"]}]}}
JSON
  echo '{"id":"html","name":"HTML","bundled":true,"contributes":{"fileEditors":[{"id":"editor","label":"HTML","selector":["*.htm"]}]}}' \
    > "$tmp/t/extensions/html/margin-extension.json"
  # Not bundled: its words are not checked.
  echo '{"id":"wordcraft","name":"WordCraft","contributes":{"fileEditors":[{"id":"document","label":"Word","selector":["*.docx"]}]}}' \
    > "$tmp/t/extensions/other/margin-extension.json"
}

# run_check: sets status and out.
run_check() {
  status=0
  out=$("$CHECK" "$tmp/t" 2>&1) || status=$?
}

# expect_hit <name> <file> <line number> <word>: the check exits 1 and names file, line and word.
expect_hit() {
  run_check
  if [ "$status" = 1 ] && printf '%s\n' "$out" | grep -qF "$2:$3: $4"; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1 (status $status)"
    printf '%s\n' "$out" | sed 's/^/  /'
  fi
}

expect_ok() {
  run_check
  if [ "$status" = 0 ] && [ "$(printf '%s\n' "$out" | wc -l | tr -d ' ')" = 1 ] && [[ $out == core-names:* ]]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1 (status $status)"
    printf '%s\n' "$out" | sed 's/^/  /'
  fi
}

expect_fail() {
  run_check
  if [ "$status" = 1 ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1 (status $status)"
    printf '%s\n' "$out" | sed 's/^/  /'
  fi
}

LIB=crates/core/src/lib.rs
# put <file> <text...>: writes the file from its arguments, one line each.
put() {
  local f=$tmp/t/$1
  shift
  mkdir -p "$(dirname "$f")"
  printf '%s\n' "$@" > "$f"
}

# S1: a clean tree prints one summary line.
new_tree
put $LIB 'fn main() { let x = "serde_json"; let y = codegen(); let z = media_player(); }'
expect_ok "clean tree, generic words code and media are free, serde_json is not a type"

# S2: one case per form.
new_tree; put $LIB 'fn a() {}' 'let x = "md";'
expect_hit 'a file type as a literal' $LIB 2 md
new_tree; put $LIB 'let x = "*.png";'
expect_hit 'a glob' $LIB 1 png
new_tree; put $LIB 'let x = ".png";'
expect_hit 'a dotted type' $LIB 1 png
new_tree; put $LIB 'let name = "untitled.html";'
expect_hit 'a file name ending in a type' $LIB 1 html
new_tree; put $LIB '// opens Markdown'
expect_hit 'a name in a comment' $LIB 1 markdown
new_tree; put $LIB 'let id = "markdown.editor";'
expect_hit 'an editor id' $LIB 1 markdown.editor
new_tree; put $LIB 'struct MarkdownView;'
expect_hit 'a name inside a camel case identifier' $LIB 1 markdown
new_tree; put $LIB 'fn markdown_source() {}'
expect_hit 'a name inside a snake case identifier' $LIB 1 markdown
new_tree; put $LIB 'fn is_html() {}'
expect_hit 'a type name inside an identifier' $LIB 1 html
new_tree; put $LIB 'struct MediaPreview;'
expect_hit 'the phrase Media preview' $LIB 1 'media preview'
new_tree; put $LIB 'let m = "mermaid";'
expect_hit 'a component module name' $LIB 1 mermaid
new_tree; put crates/core/build.rs 'let x = "md";'
expect_hit 'build.rs counts' crates/core/build.rs 1 md
new_tree; put crates/core/src/deep/mod.rs 'let x = "md";'
expect_hit 'a nested source file' crates/core/src/deep/mod.rs 1 md
new_tree; put $LIB 'let x = "docx"; let w = "WordCraft";'
expect_ok 'an extension that is not bundled is not checked'
new_tree; put $LIB 'let x = "a.md"; let y = "b.png";'
run_check
if [ "$status" = 1 ] && [ "$(printf '%s\n' "$out" | grep -c "^$LIB:1: ")" = 2 ]; then pass=$((pass + 1)); else fail=$((fail + 1)); echo "FAIL: two words on one line are both named"; printf '%s\n' "$out"; fi

# S3: one case per exemption.
new_tree; put $LIB 'fn a() {}' '#[cfg(test)]' 'mod tests {' '    fn t() { let x = "md"; }' '}' 'fn b() {}'
expect_ok 'a cfg(test) module'
new_tree; put $LIB '#[cfg(test)]' 'mod tests {' '    fn t() {' '        let x = "md";' '    }' '    fn u() { let x = r#"}"#; }' '}' 'let y = "png";'
expect_hit 'code after a cfg(test) module is checked' $LIB 8 png
new_tree; put $LIB '#[cfg(test)]' 'mod tests;'
expect_ok 'a cfg(test) module in another file'
new_tree; put $LIB '#[cfg(test)]' '#[allow(clippy::unwrap_used)]' 'fn helper() { let x = "md"; }' 'let y = "png";'
expect_hit 'a cfg(test) function ends where it ends' $LIB 4 png
new_tree; put crates/core/src/tests/a.rs 'let x = "md";'
expect_ok 'a file under tests/'
new_tree; put crates/core/src/tests.rs 'let x = "md";'
expect_ok 'tests.rs'
new_tree; put crates/core/fixtures/a.rs 'let x = "md";'; put crates/core/src/lib.rs 'fn a() {}'
expect_ok 'a fixtures folder'
new_tree; put crates/margin/src/capture.rs 'let x = "md";'
expect_ok 'capture.rs'
new_tree; put crates/margin/src/capture/mod.rs 'let x = "md";'
expect_ok 'the capture folder'
new_tree; put crates/margin-agent-cli/src/bin/margin-fake-agent.rs 'let x = "md";'
expect_ok 'the fake agent binary'
new_tree; put $LIB '// core-names: allow migration data' 'let x = "md";' 'let y = "png";' '// core-names: end' 'let z = "gif";' 'let w = "html";'
expect_hit 'after an allowed region' $LIB 6 html
new_tree; put $LIB '// core-names: allow migration data' 'let x = "md";' '// core-names: end'
expect_ok 'a region with a reason'
new_tree; put $LIB 'let x = "md"; // core-names: allow migration data' 'let y = "png";'
expect_hit 'a single allowed line does not cover the next line' $LIB 2 png
new_tree; put $LIB 'let x = "md"; // core-names: allow migration data'
expect_ok 'a single line with a reason'
new_tree; put $LIB '// core-names: allow' 'let x = "md";' '// core-names: end'
expect_hit 'a region without a reason' $LIB 1 'core-names allow comment without a reason'
new_tree; put $LIB 'let x = "md"; // core-names: allow'
expect_hit 'a single line without a reason' $LIB 1 'core-names allow comment without a reason'
new_tree; put $LIB '// core-names: allow   ' 'let x = 1;' '// core-names: end'
expect_fail 'a reason of only spaces'

echo "core-names-test: $pass passed, $fail failed"
[ "$fail" = 0 ]
