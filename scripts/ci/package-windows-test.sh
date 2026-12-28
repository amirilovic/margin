#!/usr/bin/env bash
# Tests scripts/package-windows.sh with a stand-in margin.exe and an empty catalog, so it runs on
# any system. It never builds margin.
# Run from anywhere: scripts/ci/package-windows-test.sh
#
#   S1  a bsdtar that writes zips: the result is a zip with Margin/margin.exe and catalog/index.json.
#       Skipped, with a line saying so, when no such tar is found (GNU tar systems without bsdtar).
#   S2  a tar that writes a plain tar file for a .zip name, as Git Bash's GNU tar does: the script
#       fails and says the file is not a zip.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SCRIPT=$ROOT/scripts/package-windows.sh
TMP=$(mktemp -d)
trap 'rm -rf -- "${TMP:?}"' EXIT

pass=0
fail=0
ok() { pass=$((pass + 1)); }
no() {
  fail=$((fail + 1))
  echo "FAIL: $*"
}
contains() { # name haystack needle
  if [[ $2 == *"$3"* ]]; then ok; else no "$1: output does not contain \"$3\""$'\n'"$2"; fi
}

VERSION=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "margin") | .version')
mkdir -p "$TMP/target/release" "$TMP/catalog"
printf 'MZ stand-in\n' >"$TMP/target/release/margin.exe"
printf '{"extensions":[]}\n' >"$TMP/catalog/index.json"

run() { # dist zip_tar -> output, and the exit status in $status
  status=0
  out=$(CARGO_TARGET_DIR="$TMP/target" CATALOG_DIR="$TMP/catalog" DIST="$1" ZIP_TAR="$2" SYSTEMROOT='' \
    "$SCRIPT" 2>&1) || status=$?
}

# A tar that writes zips: bsdtar by name, or the system tar when it is bsdtar (macOS).
zip_tar=""
if command -v bsdtar >/dev/null; then
  zip_tar=bsdtar
elif grep -q bsdtar <<<"$(tar --version 2>/dev/null)"; then
  zip_tar=tar
fi
if [ -n "$zip_tar" ]; then
  run "$TMP/s1" "$zip_tar"
  if [ "$status" = 0 ]; then ok; else no "S1 the script fails with $zip_tar: $out"; fi
  zip=$TMP/s1/Margin-$VERSION-windows-x64.zip
  contains "S1 names the zip" "$out" "package-windows: $zip"
  magic=$(head -c 4 "$zip" 2>/dev/null | od -An -tx1 | tr -d ' \n')
  if [ "$magic" = 504b0304 ]; then ok; else no "S1 the file starts with $magic, not a zip signature"; fi
  listing=$("$zip_tar" -tf "$zip" 2>&1 || true)
  contains "S1 holds the program" "$listing" "Margin/margin.exe"
  contains "S1 holds the catalog" "$listing" "catalog/index.json"
  contains "S1 holds the help" "$listing" "Margin/Margin Help.md"
else
  echo "package-windows-test: no bsdtar here, S1 skipped (the windows-core job packs a real zip)"
fi

# A tar that ignores the zip format and writes a plain tar file, as GNU tar does.
cat >"$TMP/gnu-tar" <<'STUB'
#!/usr/bin/env bash
args=()
for a in "$@"; do
  case $a in --format=zip) ;; *) args+=("$a") ;; esac
done
if [ "${args[0]}" = -c ]; then
  exec tar --format=ustar "${args[@]}"
fi
exec tar "${args[@]}"
STUB
chmod +x "$TMP/gnu-tar"
run "$TMP/s2" "$TMP/gnu-tar"
if [ "$status" != 0 ]; then ok; else no "S2 the script passes with a plain tar file"; fi
contains "S2 says the file is not a zip" "$out" "is not a zip file"

echo "package-windows-test: $pass passed, $fail failed"
[ "$fail" = 0 ]
