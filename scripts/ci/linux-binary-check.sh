#!/usr/bin/env bash
# Checks the ELF files inside a Linux AppImage before it ships, so it starts on a stock desktop.
#
#   scripts/ci/linux-binary-check.sh <AppImage>
#   scripts/ci/linux-binary-check.sh --dir <extracted AppDir>
#   scripts/ci/linux-binary-check.sh --fixture <margin|margin-webview|other> <needed.txt> <symbols.txt>
#
# For every ELF file it reads the NEEDED libraries (readelf -d) and the glibc symbol versions
# (objdump -T), and fails when
#   - a NEEDED library is not on the allowlist below (what stock Ubuntu 22.04, Debian 12 and
#     Fedora 38 desktops ship: glibc, libgcc_s, libxkbcommon, libwayland-client, libxcb and its
#     extensions, libX11-xcb, libfontconfig, libfreetype),
#   - margin itself needs GTK, WebKitGTK or GStreamer (they load at run time, or live in the helper),
#   - only margin-webview may need GTK 3 and WebKitGTK 4.1 (and the libraries they bring),
#   - a file needs a glibc symbol newer than 2.35 (Ubuntu 22.04).
# --fixture checks one file from saved `readelf -d` and `objdump -T` output, for the tests.
# bash 3.2 safe: the fixture mode runs on the Mac too.
set -euo pipefail

MAX_GLIBC=2.35

# Matched against the whole library name, with * as a wildcard.
BASE_ALLOWED="libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libutil.so.1
 libgcc_s.so.1 ld-linux-x86-64.so.2 libxkbcommon.so.0 libxkbcommon-x11.so.0
 libwayland-client.so.0 libwayland-cursor.so.0 libwayland-egl.so.1 libxcb.so.1 libxcb-*.so.*
 libX11-xcb.so.1 libfontconfig.so.1 libfreetype.so.6"
# Only the helper may need these: GTK 3, WebKitGTK 4.1 and what GTK's own headers pull in.
HELPER_ALLOWED="libgtk-3.so.0 libgdk-3.so.0 libwebkit2gtk-4.1.so.0 libjavascriptcore*.so.* libsoup-3.0.so.0
 libglib-2.0.so.0 libgobject-2.0.so.0 libgio-2.0.so.0 libgmodule-2.0.so.0 libcairo.so.2
 libcairo-gobject.so.2 libpango-1.0.so.0 libpangocairo-1.0.so.0 libgdk_pixbuf-2.0.so.0
 libatk-1.0.so.0 libX11.so.6 libXext.so.6 libXrender.so.1 libepoxy.so.0 libharfbuzz.so.0
 libstdc++.so.6"
# margin must never need these: they load at run time or live in the helper.
FORBIDDEN='^(libgtk|libgdk|libwebkit|libjavascriptcore|libsoup|libgstreamer|libgst[a-z])'

# in_list <name> <list>: name matches one pattern of the list.
in_list() {
  local pattern
  for pattern in $2; do
    # shellcheck disable=SC2254
    case $1 in $pattern) return 0 ;; esac
  done
  return 1
}

# glibc_newer <version>: the version is newer than $MAX_GLIBC.
glibc_newer() {
  local a_major a_minor b_major b_minor
  a_major=${1%%.*}
  a_minor=${1#*.}
  a_minor=${a_minor%%.*}
  b_major=${MAX_GLIBC%%.*}
  b_minor=${MAX_GLIBC#*.}
  [ "$a_major" -gt "$b_major" ] || { [ "$a_major" -eq "$b_major" ] && [ "$a_minor" -gt "$b_minor" ]; }
}

# check_text <label> <role> <readelf -d text> <objdump -T text>: prints problems, returns 1 on any.
check_text() {
  local label=$1 role=$2 dynamic=$3 symbols=$4 bad=0 lib version
  local needed
  needed=$(printf '%s\n' "$dynamic" | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p')
  for lib in $needed; do
    if [ "$role" = margin ] && grep -Eq "$FORBIDDEN" <<< "$lib"; then
      echo "FAIL $label needs $lib, which margin must not link (GTK, WebKitGTK and GStreamer load at run time or live in the helper)" >&2
      bad=1
    elif in_list "$lib" "$BASE_ALLOWED"; then
      :
    elif [ "$role" = margin-webview ] && in_list "$lib" "$HELPER_ALLOWED"; then
      :
    else
      echo "FAIL $label needs $lib, which a stock Ubuntu 22.04, Debian 12 and Fedora 38 desktop does not all ship" >&2
      bad=1
    fi
  done
  version=$(printf '%s\n' "$symbols" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -t. -k1,1n -k2,2n -k3,3n -u | tail -n1 || true)
  if [ -n "$version" ] && glibc_newer "$version"; then
    echo "FAIL $label needs glibc symbol version $version, newer than $MAX_GLIBC (Ubuntu 22.04)" >&2
    bad=1
  fi
  echo "$label: role=$role needed=$(printf '%s' "$needed" | tr '\n' ',' | sed 's/,$//') glibc=${version:-none}"
  return $bad
}

# role_of <file name>
role_of() {
  case $1 in
    margin) echo margin ;;
    margin-webview) echo margin-webview ;;
    *) echo other ;;
  esac
}

usage() {
  echo "usage: linux-binary-check.sh <AppImage> | --dir <AppDir> | --fixture <role> <needed.txt> <symbols.txt>" >&2
  exit 2
}

[ $# -ge 1 ] || usage
if [ "$1" = --fixture ]; then
  [ $# -eq 4 ] || usage
  check_text "$2" "$2" "$(cat "$3")" "$(cat "$4")"
  exit $?
fi

for tool in readelf objdump; do
  command -v "$tool" > /dev/null || { echo "linux-binary-check: needs $tool (binutils)" >&2; exit 2; }
done

work=""
cleanup() { [ -z "$work" ] || rm -rf -- "$work"; }
trap cleanup EXIT
if [ "$1" = --dir ]; then
  [ $# -eq 2 ] && [ -d "$2" ] || usage
  root=$2
else
  [ $# -eq 1 ] && [ -f "$1" ] || usage
  work=$(mktemp -d)
  image=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
  (cd "$work" && "$image" --appimage-extract > /dev/null) || { echo "linux-binary-check: cannot extract $1" >&2; exit 1; }
  root=$work/squashfs-root
fi

fail=0
count=0
while IFS= read -r -d '' file; do
  # ELF magic: 7f 45 4c 46.
  [ "$(head -c 4 "$file" | od -An -tx1 | tr -d ' \n')" = 7f454c46 ] || continue
  count=$((count + 1))
  rel=${file#"$root"/}
  name=$(basename "$file")
  check_text "$rel" "$(role_of "$name")" "$(readelf -d "$file" 2> /dev/null || true)" "$(objdump -T "$file" 2> /dev/null || true)" || fail=1
done < <(find "$root" -type f -print0)
if [ "$count" -eq 0 ]; then
  echo "FAIL no ELF file in $1" >&2
  exit 1
fi
[ -x "$root/usr/bin/margin" ] || { echo "FAIL $root/usr/bin/margin is missing" >&2; fail=1; }
echo "linux-binary-check: $count ELF files checked"
exit $fail
