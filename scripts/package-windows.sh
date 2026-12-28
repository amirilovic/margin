#!/bin/bash
# Builds dist/Margin-<version>-windows-x64.zip from the margin build and the catalog. Run it in Git
# Bash on Windows after scripts/package-extensions.sh.
#
#   Margin\margin.exe
#   Margin\Margin Help.md
#   Margin\extensions\<id>\<version>\...   the default extensions, unpacked
#   catalog\index.json and the archives     the catalog the app offers in Settings
#
# Usage: scripts/package-windows.sh
#
# Environment:
#   CARGO_TARGET_DIR   where margin is built (default: target/ in this repo).
#   PROFILE            debug or release (default: release).
#   CATALOG_DIR        the packed catalog (default: dist/catalog).
#   DIST               output folder (default: dist).
#   ZIP_TAR            the bsdtar that writes the zip (default: tar.exe in Windows' System32, or
#                      `tar` elsewhere). Git Bash's own `tar` is GNU tar, which cannot write a zip:
#                      given -a and a .zip name it writes a plain tar file and reports no error.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
PROFILE=${PROFILE:-release}
CATALOG_DIR=${CATALOG_DIR:-$ROOT/dist/catalog}
DIST=${DIST:-$ROOT/dist}

die() {
  echo "package-windows: $*" >&2
  exit 1
}
command -v jq >/dev/null || die "needs jq"
# jq.exe writes CRLF line ends, which would end up in file names and ids.
jq() { command jq "$@" | tr -d '\r'; }
case $PROFILE in debug | release) ;; *) die "PROFILE is debug or release" ;; esac
BIN=$TARGET/$PROFILE/margin.exe
[ -f "$BIN" ] || die "$BIN is not built (cargo build -p margin --bin margin)"
[ -f "$CATALOG_DIR/index.json" ] || die "$CATALOG_DIR/index.json is missing; run scripts/package-extensions.sh"

VERSION=$(cargo metadata --manifest-path "$ROOT/Cargo.toml" --no-deps --format-version 1 |
  jq -r '.packages[] | select(.name == "margin") | .version')

STAGE=$DIST/windows
rm -rf -- "${STAGE:?}"
mkdir -p "$STAGE/Margin" "$STAGE/catalog"
cp "$BIN" "$STAGE/Margin/margin.exe"
cp "$ROOT/crates/margin/HELP.md" "$STAGE/Margin/Margin Help.md"
cp "$CATALOG_DIR"/* "$STAGE/catalog/"

# The default extensions: each bundled catalog entry's archive for this system, unpacked.
while IFS=$'\t' read -r id version archive; do
  [ -n "$id" ] || continue
  dest=$STAGE/Margin/extensions/$id/$version
  mkdir -p "$dest"
  tar -xzf "$CATALOG_DIR/$archive" -C "$dest"
  [ -f "$dest/margin-extension.json" ] || die "$archive holds no margin-extension.json"
  echo "package-windows: default extension $id $version"
done < <(jq -r '.extensions[] | select(.bundled == true) | [.id, .version, (.platforms.any // .platforms["windows-x64"] // empty).url] | @tsv' "$CATALOG_DIR/index.json")

# A native Windows program gets Windows paths; elsewhere the path stays as it is.
native_path() {
  if command -v cygpath >/dev/null; then cygpath -w "$1"; else printf '%s' "$1"; fi
}
if [ -n "${ZIP_TAR:-}" ]; then
  :
elif [ -n "${SYSTEMROOT:-}" ] && command -v cygpath >/dev/null; then
  ZIP_TAR=$(cygpath -u "$SYSTEMROOT")/System32/tar.exe
else
  ZIP_TAR=tar
fi
command -v "$ZIP_TAR" >/dev/null || die "$ZIP_TAR is missing; it writes the zip"

# An absolute path, because the pack step runs inside the stage folder.
ZIP=$(cd "$DIST" && pwd)/Margin-$VERSION-windows-x64.zip
rm -f -- "$ZIP"
(cd "$STAGE" && "$ZIP_TAR" -c --format=zip -f "$(native_path "$ZIP")" Margin catalog)

# The file must be a zip that Windows Explorer and the updater open: the zip signature first, and
# the program and the catalog inside.
magic=$(head -c 4 "$ZIP" | od -An -tx1 | tr -d ' \n')
[ "$magic" = 504b0304 ] || die "$ZIP is not a zip file (it starts with $magic); $ZIP_TAR wrote another format"
listing=$("$ZIP_TAR" -tf "$(native_path "$ZIP")" | tr -d '\r') || die "$ZIP_TAR cannot read $ZIP back"
for entry in Margin/margin.exe catalog/index.json; do
  grep -qx -- "$entry" <<<"$listing" || die "$ZIP has no $entry"
done
echo "package-windows: $ZIP"
