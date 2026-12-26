#!/bin/bash
# Packs every extension in extensions/* into dist/catalog, plus the catalog index.json that lists
# them (designs/PROTOCOL.md, "Catalog"; designs/EXTENSIONS.md, "Catalog entry").
#
# A surface extension (no "type" in its manifest) is one <id>-<version>-<platform>.tar.gz, where the
# platform is macos-arm64 (on a Mac), windows-x64 (in Git Bash on Windows) or linux-x64 (on x86_64 Linux), with its manifest,
# tools.json, the templates its `create` entries name and the executable for this system. A component or web extension is one <id>-<version>-any.tar.gz with its manifest and every
# file it ships, the same on every platform. If it has a build.sh, that runs first (it builds
# the .wasm files, which are never committed).
#
# Usage: scripts/package-extensions.sh [--no-build] [extension ...]
#
#   --no-build   use the executables already built instead of running cargo build.
#   extension    only these folder names under extensions/ (default: all of them).
#
# Environment:
#   CARGO_TARGET_DIR   where the executables are built (default: each extension's own target/).
#   PROFILE            cargo profile: release, debug or another profile (default: release, built
#                      without debug info, as the catalog ships it).
#   CATALOG_DIR        output folder (default: dist/catalog).
#   SIGN_IDENTITY      the codesign identity for the macOS executables (default: -, an ad hoc
#                      signature). A Developer ID hash or name signs with the hardened runtime and
#                      a secure timestamp.
#   HARDENED_RUNTIME   1 adds the hardened runtime also to an ad hoc signature, to test it locally.
#   SIGN_KEYCHAIN      the keychain that holds SIGN_IDENTITY (default: the user's search list).
#
# Every archive also carries a licenses/ folder: the root licences, THIRD-PARTY-NOTICES.md, the
# full texts in the root licenses/ folder, and the licence and NOTICE files of each vendored crate
# (licenses/vendor/<crate>/). Install reads the manifest and the files it names, so the extra
# folder changes nothing there.
#
# Extensions not named keep their archive and catalog entry from an earlier run.
set -euo pipefail
shopt -s nullglob

ROOT=$(cd "$(dirname "$0")/.." && pwd)
PROFILE=${PROFILE:-release}
# What ships needs no debug info, and it would only grow the build folder.
export CARGO_PROFILE_RELEASE_DEBUG=${CARGO_PROFILE_RELEASE_DEBUG:-0}
OUT=${CATALOG_DIR:-$ROOT/dist/catalog}
SIGN_IDENTITY=${SIGN_IDENTITY:--}
case "$(uname -s)" in
  Darwin) PLATFORM=macos-arm64 ;;
  MINGW* | MSYS*) PLATFORM=windows-x64 ;;
  Linux) PLATFORM=linux-x64 ;;
  *) PLATFORM=unsupported ;;
esac
BUILD=1
if [ "${1:-}" = --no-build ]; then
  BUILD=0
  shift
fi

die() {
  echo "package-extensions: $*" >&2
  exit 1
}
case $PLATFORM in
  macos-arm64) [ "$(uname -m)" = arm64 ] || die "this Mac is not $PLATFORM" ;;
  windows-x64) ;;
  linux-x64) [ "$(uname -m)" = x86_64 ] || die "this machine is not $PLATFORM" ;;
  *) die "this system has no extension platform" ;;
esac
command -v jq >/dev/null || die "needs jq"
# jq.exe writes CRLF line ends, which would end up in file names and ids.
if [ "$PLATFORM" = windows-x64 ]; then
  jq() { command jq "$@" | tr -d '\r'; }
fi

case $PROFILE in
  debug) PROFILE_FLAG=""; PROFILE_DIR=debug ;;
  release) PROFILE_FLAG="--release"; PROFILE_DIR=release ;;
  *) PROFILE_FLAG="--profile=$PROFILE"; PROFILE_DIR=$PROFILE ;;
esac

names=()
if [ $# -gt 0 ]; then
  names=("$@")
else
  for manifest in "$ROOT"/extensions/*/margin-extension.json; do
    names+=("$(basename "$(dirname "$manifest")")")
  done
fi
[ ${#names[@]} -gt 0 ] || die "no extensions in $ROOT/extensions"

# add_licenses <package folder> <extension source folder>
add_licenses() {
  local src=$2 dest=$1/licenses crate file
  mkdir -p "$dest"
  for file in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.md; do
    [ -f "$ROOT/$file" ] || die "$ROOT/$file is missing"
    cp "$ROOT/$file" "$dest/$file"
  done
  cp -R "$ROOT"/licenses/. "$dest/"
  for crate in "$src"/vendor/*/; do
    [ -d "$crate" ] || continue
    mkdir -p "$dest/vendor/$(basename "$crate")"
    for file in "$crate"LICENSE* "$crate"NOTICE* "$crate"COPYING*; do
      if [ -f "$file" ]; then cp "$file" "$dest/vendor/$(basename "$crate")/"; fi
    done
    if [ -d "${crate}licenses" ]; then
      cp -R "${crate}licenses" "$dest/vendor/$(basename "$crate")/licenses"
    fi
  done
}

mkdir -p "$OUT"
INDEX=$OUT/index.json
[ -f "$INDEX" ] || echo '{"catalogVersion":1,"extensions":[]}' > "$INDEX"
STAGE=$(mktemp -d)
trap 'rm -rf -- "${STAGE:?}"' EXIT

for name in "${names[@]}"; do
  src=$ROOT/extensions/$name
  manifest=$src/margin-extension.json
  [ -f "$manifest" ] || die "$src has no margin-extension.json"
  jq -e '(.id | type == "string") and (.version | type == "string") and (.contributes.fileEditors | type == "array")' \
    "$manifest" >/dev/null || die "$manifest needs an id, a version and contributes.fileEditors"
  id=$(jq -r .id "$manifest")
  version=$(jq -r .version "$manifest")
  type=$(jq -r '.type // "surface"' "$manifest")
  case $type in
    surface | component | web) ;;
    *) die "$manifest: type is surface, component or web, not $type" ;;
  esac
  # Both become folder names in Margin (extensions/<id>/<version>), with the same rule it checks.
  for part in "$id" "$version"; do
    case $part in
      '' | .* | *[!A-Za-z0-9._+-]*) die "$manifest: \"$part\" can't be a folder name" ;;
    esac
  done
  echo "== $id $version $type ($src)"

  pkg=$STAGE/$id
  mkdir -p "$pkg"
  if [ "$type" = surface ]; then
    platform=$PLATFORM
    TARGET=${CARGO_TARGET_DIR:-$src/target}
    cp "$manifest" "$pkg/"
    # tools.json and the templates the create entries name.
    while IFS= read -r file; do
      [ -n "$file" ] || continue
      [ -f "$src/$file" ] || die "$id names $file, which is missing"
      mkdir -p "$pkg/$(dirname "$file")"
      cp "$src/$file" "$pkg/$file"
    done < <(jq -r '[.contributes.fileEditors[] | (.tools // empty), (.create // [] | .[].template // empty)] | unique | .[]' "$manifest")

    # The executables for this Mac, as the manifest names them (for example bin/figcraft-margin).
    exes=0
    while IFS= read -r exe; do
      [ -n "$exe" ] || continue
      exes=$((exes + 1))
      bin=$(basename "$exe")
      bin=${bin%.exe}
      if [ $BUILD = 1 ]; then
        # shellcheck disable=SC2086
        cargo build --manifest-path "$src/Cargo.toml" --target-dir "$TARGET" $PROFILE_FLAG --bin "$bin"
      fi
      built=$TARGET/$PROFILE_DIR/$bin
      if [ $PLATFORM = windows-x64 ]; then built=$built.exe; fi
      [ -x "$built" ] || die "$built is not built"
      mkdir -p "$pkg/$(dirname "$exe")"
      cp "$built" "$pkg/$exe"
      # Symbols and debug info are a large part of the size. Stripping breaks the linker's ad-hoc
      # signature, so sign again: Apple silicon runs no unsigned code.
      if [ $PLATFORM = macos-arm64 ]; then
        strip -S -x "$pkg/$exe"
        sign_args=(--force --sign "$SIGN_IDENTITY")
        if [ "$SIGN_IDENTITY" != - ] || [ "${HARDENED_RUNTIME:-0}" = 1 ]; then
          sign_args+=(--options runtime)
        fi
        # An ad hoc signature has no certificate to timestamp.
        if [ "$SIGN_IDENTITY" != - ]; then
          sign_args+=(--timestamp)
        fi
        if [ -n "${SIGN_KEYCHAIN:-}" ]; then
          sign_args+=(--keychain "$SIGN_KEYCHAIN")
        fi
        codesign "${sign_args[@]}" "$pkg/$exe" || die "codesign failed for $exe"
        codesign --verify --strict "$pkg/$exe" || die "$exe does not verify after signing"
      fi
    done < <(jq -r --arg p "$PLATFORM" '[.contributes.fileEditors[].executable[$p] // empty] | unique | .[]' "$manifest")
    [ $exes -gt 0 ] || die "$id has no $PLATFORM executable"

  else
    platform=any
    [ "$(jq -r '.marginApi' "$manifest")" = 2 ] || die "$id: a $type extension needs marginApi 2"
    if [ $BUILD = 1 ] && [ -x "$src/build.sh" ]; then
      (cd "$src" && ./build.sh)
    fi
    # Everything the extension ships, except what only builds it.
    (cd "$src" && COPYFILE_DISABLE=1 tar -cf - --exclude ./target --exclude ./src --exclude ./Cargo.toml --exclude ./Cargo.lock --exclude ./build.sh \
      --exclude ./check.sh --exclude ./node_modules --exclude ./scripts --exclude .DS_Store \
      --exclude .gitignore --exclude grammars.lock --exclude "grammars/.stamp*" --exclude "*.test.js" --exclude package.json .) | tar -xf - -C "$pkg"
    # The files the manifest names must be there: the module, the extra modules, the exporter
    # module, the entry page and the language contributions.
    while IFS= read -r file; do
      [ -n "$file" ] || continue
      [ -f "$pkg/$file" ] || die "$id names $file, which is missing (does build.sh make it?)"
    done < <(jq -r '[.component.module // empty, (.component.modules // {} | .[].module), .exporter.module // empty, .web.entry // empty,
      (.contributes.languages // [] | .[] | (.grammar // empty), (.highlights // empty), (.injections // empty), (.locals // empty))] | .[]' "$manifest")
  fi

  add_licenses "$pkg" "$src"

  archive=$id-$version-$platform.tar.gz
  # Older archives of this extension go; the catalog lists only the new one.
  for old in "${OUT:?}/${id:?}"-[0-9]*-"${platform:?}".tar.gz; do
    rm -f -- "$old"
  done
  COPYFILE_DISABLE=1 tar -czf "$OUT/$archive" -C "$pkg" .
  if command -v sha256sum >/dev/null; then
    sha=$(sha256sum "$OUT/$archive" | cut -d' ' -f1)
  else
    sha=$(shasum -a 256 "$OUT/$archive" | cut -d' ' -f1)
  fi
  size=$(wc -c < "$OUT/$archive" | tr -d ' ')
  echo "   $archive  $size bytes  sha256 $sha"

  entry=$(jq --arg url "$archive" --arg sha "$sha" --argjson size "$size" --arg p "$platform" '{
      id, name, version,
      type: (.type // "surface"),
      marginApi: (.marginApi // 1),
      bundled: (.bundled // false),
      description: (.description // ""),
      selector: ([.contributes.fileEditors[].selector[]] | unique),
      create: [.contributes.fileEditors[].create // [] | .[] | {label: .label, extension: .extension} + (if .group then {group: .group} else {} end) + (if .order != null then {order: .order} else {} end)],
      fileTypes: (.contributes.fileTypes // []),
      platforms: {($p): {url: $url, sha256: $sha, size: $size}}
    }' "$manifest")
  # An entry of the same id and version from another platform keeps its platforms.
  jq --argjson e "$entry" '(.extensions | map(select(.id == $e.id and .version == $e.version)) | first // {}) as $old
    | .extensions = ([.extensions[] | select(.id != $e.id)] + [$e | .platforms = (($old.platforms // {}) + .platforms)] | sort_by(.id))' \
    "$INDEX" > "$INDEX.tmp"
  mv "$INDEX.tmp" "$INDEX"
done

echo "catalog: $INDEX"
jq -r '.extensions[] | "  \(.id) \(.version): \(.selector | join(" "))"' "$INDEX"
