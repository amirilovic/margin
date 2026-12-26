#!/usr/bin/env bash
# Tests scripts/ci/linux-binary-check.sh on saved `readelf -d` and `objdump -T` output.
# bash 3.2 safe (the Mac runs it too).
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
CHECK=$HERE/linux-binary-check.sh
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
pass=0
fail=0

# needed <lib>...: the lines of readelf -d for those libraries.
needed() {
  echo "Dynamic section at offset 0x1000 contains 20 entries:"
  echo "  Tag        Type                         Name/Value"
  local lib
  for lib in "$@"; do printf ' 0x0000000000000001 (NEEDED)             Shared library: [%s]\n' "$lib"; done
  echo " 0x000000000000000c (INIT)               0x1000"
}
# symbols <glibc version>...: the lines of objdump -T.
symbols() {
  echo "margin:     file format elf64-x86-64"
  echo "DYNAMIC SYMBOL TABLE:"
  local v
  for v in "$@"; do printf '0000000000000000      DF *UND*  0000000000000000  GLIBC_%s memcpy\n' "$v"; done
  echo "0000000000000000      DF *UND*  0000000000000000  (GCC_3.0)  _Unwind_Resume"
}

# case_ <name> <expected status> <expected text in the output> <role> <needed text> <symbols text>
case_() {
  printf '%s\n' "$5" > "$tmp/needed.txt"
  printf '%s\n' "$6" > "$tmp/symbols.txt"
  local out status
  out=$("$CHECK" --fixture "$4" "$tmp/needed.txt" "$tmp/symbols.txt" 2>&1)
  status=$?
  if [ "$status" = "$2" ] && { [ -z "$3" ] || [[ $out == *"$3"* ]]; }; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1 (status $status, expected $2, wanted \"$3\")"
    echo "$out" | sed 's/^/    /'
  fi
}

BASE_LIBS="libgcc_s.so.1 libm.so.6 libc.so.6 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libxcb.so.1 libxcb-xkb.so.1 libxcb-render.so.0 libX11-xcb.so.1 libfontconfig.so.1 libfreetype.so.6 libdl.so.2 libpthread.so.0 ld-linux-x86-64.so.2"
OLD=$(symbols 2.2.5 2.14 2.17 2.28 2.34 2.35)

# shellcheck disable=SC2086
case_ "the allowed libraries and glibc 2.35 pass" 0 "role=margin" margin "$(needed $BASE_LIBS)" "$OLD"
# shellcheck disable=SC2086
case_ "the helper may need GTK 3 and WebKitGTK 4.1" 0 "libwebkit2gtk-4.1.so.0" margin-webview "$(needed $BASE_LIBS libgtk-3.so.0 libgdk-3.so.0 libwebkit2gtk-4.1.so.0 libjavascriptcore.so.0 libglib-2.0.so.0)" "$OLD"
# shellcheck disable=SC2086
case_ "margin may not need GTK" 1 "libgtk-3.so.0, which margin must not link" margin "$(needed $BASE_LIBS libgtk-3.so.0)" "$OLD"
case_ "margin may not need WebKitGTK" 1 "libwebkit2gtk-4.1.so.0, which margin must not link" margin "$(needed libc.so.6 libwebkit2gtk-4.1.so.0)" "$OLD"
case_ "margin may not need GStreamer" 1 "libgstreamer-1.0.so.0, which margin must not link" margin "$(needed libc.so.6 libgstreamer-1.0.so.0)" "$OLD"
case_ "margin may not need libgstbase" 1 "libgstbase-1.0.so.0" margin "$(needed libc.so.6 libgstbase-1.0.so.0)" "$OLD"
case_ "the helper may not need GStreamer" 1 "libgstreamer-1.0.so.0" margin-webview "$(needed libc.so.6 libgtk-3.so.0 libgstreamer-1.0.so.0)" "$OLD"
case_ "a library no stock desktop ships fails" 1 "libssl.so.3" margin "$(needed libc.so.6 libssl.so.3)" "$OLD"
case_ "libvulkan is not linked, it fails" 1 "libvulkan.so.1" margin "$(needed libc.so.6 libvulkan.so.1)" "$OLD"
case_ "another file may not need GTK" 1 "libgtk-3.so.0" other "$(needed libc.so.6 libgtk-3.so.0)" "$OLD"
case_ "glibc 2.36 fails" 1 "glibc symbol version 2.36, newer than 2.35" margin "$(needed libc.so.6)" "$(symbols 2.17 2.36)"
case_ "glibc 2.38 fails" 1 "2.38" margin "$(needed libc.so.6)" "$(symbols 2.38)"
case_ "glibc 2.4 is older than 2.35" 0 "glibc=2.34" margin "$(needed libc.so.6)" "$(symbols 2.4 2.34)"
case_ "glibc 3.0 would fail" 1 "3.0" margin "$(needed libc.so.6)" "$(symbols 3.0)"
case_ "a static file passes" 0 "needed=" other "" ""

echo "linux-binary-check-test: $pass passed, $fail failed"
[ "$fail" = 0 ]
