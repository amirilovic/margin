#!/bin/bash
# Checks that FilmCraft's own software H.264, HEVC and AAC codecs are not in the extension (#109).
#
#   check-codecs.sh features            the dependency graph (cargo tree and cargo metadata)
#   check-codecs.sh symbols [binary]    the unstripped release binary (default: target/release)
#   check-codecs.sh all [binary]        both
#   check-codecs.sh counts [binary]     only count the removed symbols, for a positive control
#
# Exits 1 and names what it found when a check fails. Set CARGO_FLAGS=--offline to stay offline.
#
# For the Windows build set CARGO_BUILD_TARGET=x86_64-pc-windows-msvc. The dependency graph is then
# the one of that target (Media Foundation's `windows` bindings instead of the Apple frameworks),
# and `symbols` reads the .pdb the linker wrote next to the .exe (an .exe has no symbol table, and
# the symbols are not stripped from the .pdb in a debug build; a release build keeps them there
# too) and wants the Media Foundation codecs in it, not the Apple imports. A Windows executable imports
# no Media Foundation DLL: the codecs are loaded at run time (see scripts/ci/windows-binary-check.sh).
#
# For the Linux build run it on Linux, or set CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu. `features`
# reads that target's graph. `symbols` wants the GStreamer codec types of filmcraft-os-codecs in the
# binary and checks the shared libraries it needs (readelf, or llvm-readelf on a Mac): none of GStreamer,
# libav, x264, x265, fdk-aac, faad, OpenH264, libde265, VA-API, CUDA or NVDEC, because GStreamer and
# the hardware decoders are loaded at run time. FORBIDDEN_NEEDED replaces that list, for a positive
# control: FORBIDDEN_NEEDED='libc[.]so' makes `symbols` fail on any Linux binary.
set -uo pipefail
cd "$(dirname "$0")/.."
HERE=$(pwd)
FAIL=0

# Codecs removed from the build besides the software H.264, HEVC and AAC. One line each, in the
# form  name|craft-video or craft-audio feature|symbol pattern  where the pattern is an extended
# regular expression over mangled names (it may hold `|`). The feature is the one `cargo tree -e
# features` prints for the removed part, and it must not be on; `a,b` means either one, so an
# umbrella feature that brings the part back is caught too. A decision to drop another codec
# adds its line here and takes its feature out of the lists in vendor/filmcraft/Cargo.toml in the
# same commit. The patterns name the removed code and not what stays: the MPEG-2 encoder is
# 5mpeg26encode and the decoder 5mpeg27Decoder, and the E-AC-3 entry points are read_bsi,
# FrameInfo::read and decode_eac3_substream, and not the AC-3 decoder.
EXTRA_REMOVED=(
  "ProRes decoder|prores-decode,prores|11craft_video6prores6decode"
  "ProRes encoder|prores-encode,prores|11craft_video6prores6encode|ProResEncoder"
  "DNxHD and DNxHR decoder|dnx-decode,dnx|11craft_video3dnx6decode"
  "DNxHD and DNxHR encoder|dnx-encode,dnx|11craft_video3dnx6encode|DnxEncoder"
  "E-AC-3 decoder|eac3-decode|21decode_eac3_substream|3ac34eac38read_bsi|3ac34eac3.*9FrameInfo4read"
  "MPEG-2 encoder|mpeg2-encode|11craft_video5mpeg26encode"
)

# Decoders that stay. The binary must still have symbols for each, so a pattern above that cuts too
# much is caught. One line each, in the form  name|symbol pattern.
KEPT=(
  "AC-3 decoder|3ac3.*7Decoder(11audio_block|6decode)"
  "MPEG-2 and MPEG-1 decoder|11craft_video5mpeg27Decoder"
)

fail() { echo "FAIL: $*"; FAIL=1; }

check_features() {
  local tree vendored name
  tree=$(cargo tree ${CARGO_FLAGS:-} ${CARGO_BUILD_TARGET:+--target "$CARGO_BUILD_TARGET"} -e features -p filmcraft-margin 2>&1) || { echo "$tree"; fail "cargo tree failed"; return; }

  local hits
  hits=$(echo "$tree" | grep -oE '(craft-video|craft-audio) feature "(h264-decode|h264-encode|hevc-decode|aac-decode|aac-encode)"' | sort -u)
  if [ -n "$hits" ]; then
    fail "codec features are on:"; echo "$hits" | sed 's/^/  /'
  fi

  local line name feature
  for line in ${EXTRA_REMOVED[@]+"${EXTRA_REMOVED[@]}"}; do
    IFS='|' read -r name feature _ <<< "$line"
    if grep -qE "(craft-video|craft-audio) feature \"(${feature//,/|})\"" <<< "$tree"; then
      fail "the feature $feature ($name) is on"
    fi
  done

  if grep -qE 'symphonia-codec-aac v' <<< "$tree"; then
    fail "package symphonia-codec-aac is in the graph:"
    echo "$tree" | grep -E 'symphonia-codec-aac v' | sort -u | head -3 | sed 's/^/  /'
  fi

  hits=$(echo "$tree" | grep -oE 'symphonia feature "aac"' | sort -u)
  if [ -n "$hits" ]; then
    fail "symphonia has its aac feature on:"; echo "$hits" | sed 's/^/  /'
  fi

  if grep -qE '(^|[^a-z_-])craft v[0-9]' <<< "$tree"; then
    fail "the craft umbrella crate is in the graph"
  fi

  # Every FilmCraft crate that touches craft-video or craft-audio must come from vendor/.
  local meta
  meta=$(cargo metadata ${CARGO_FLAGS:-} ${CARGO_BUILD_TARGET:+--filter-platform "$CARGO_BUILD_TARGET"} --format-version 1 2>/dev/null) || { fail "cargo metadata failed"; return; }
  for name in craft-video craft-audio filmcraft-codecs filmcraft-export filmcraft-platform filmcraft-media filmcraft-interchange; do
    local where
    where=$(echo "$meta" | jq -r --arg n "$name" '[.packages[] | select(.name == $n) | (if .source == null then .manifest_path else .source end)] | join(" ")')
    if [ -z "$where" ]; then
      fail "$name is not in the graph at all"
    elif ! echo "$where" | grep -q "$HERE/vendor/"; then
      fail "$name does not come from vendor/: $where"
    elif echo "$where" | grep -qE 'git\+'; then
      fail "$name also comes from git: $where"
    fi
  done
  [ "$FAIL" = 0 ] && echo "features: ok (no software H.264, HEVC or AAC features, every codec crate from vendor/)"
}

# Mangled Rust names keep each identifier whole, prefixed with its length, so a module path reads
# like 11craft_video4h2646decode5cavlc.
PATTERNS=(
  'H264Decoder' 'HevcDecoder' 'H264Encoder' '[0-9]AacEncoder'
  '11craft_video4h2646decode(5cabac|5cavlc|7deblock|5inter|5intra|9transform|8slicedec|7picture|7decoder)'
  '11craft_video4hevc6decode(5cabac|7deblock|5inter|5intra|9transform|8slicedec|7picture|7decoder|3sao)'
  '11craft_video4h2646encode'
  '11craft_audio3aac(7decoder|7encoder|3sbr|7huffman|4mdct|3tns|3ics)'
  '19symphonia_codec_aac'
)

for line in ${EXTRA_REMOVED[@]+"${EXTRA_REMOVED[@]}"}; do
  IFS='|' read -r _ _ rest <<< "$line"
  PATTERNS+=("$rest")
done

# A Windows executable has no symbol table: the linker writes the names to a .pdb next to it, which
# holds them as text (the same mangled names as on the Mac). So for the Windows target the symbols
# are the strings of that .pdb, and the binary's own name is only used to find it.
windows_target() { case "${CARGO_BUILD_TARGET:-}" in *windows*) return 0 ;; *) return 1 ;; esac; }

linux_target() {
  case "${CARGO_BUILD_TARGET:-}" in
    *linux*) return 0 ;;
    '') [ "$(uname -s)" = Linux ] ;;
    *) return 1 ;;
  esac
}

# The tools that read an ELF file: the system's on Linux, LLVM's on a Mac (`brew install llvm`).
tool() { # name
  if command -v "$1" >/dev/null 2>&1 && ! { [ "$(uname -s)" = Darwin ] && [ "$1" = nm ]; }; then echo "$1"; return; fi
  for t in "llvm-$1" "/opt/homebrew/opt/llvm/bin/llvm-$1" "/usr/local/opt/llvm/bin/llvm-$1"; do
    if command -v "$t" >/dev/null 2>&1; then echo "$t"; return; fi
  done
  echo "$1"
}

count_symbols() { # binary pattern
  if linux_target; then
    "$(tool nm)" "$1" 2>/dev/null | grep -cE "$2"
    return
  fi
  if windows_target; then
    local pdb=${1%.exe}.pdb
    pdb=$(dirname "$pdb")/$(basename "$pdb" | tr '-' '_')
    [ -f "$pdb" ] || { echo 0; return; }
    strings -a "$pdb" 2>/dev/null | grep -cE "$2"
  else
    nm "$1" 2>/dev/null | grep -cE "$2"
  fi
}

check_symbols() {
  local bin=${1:-$(cd "$HERE/../.." && echo "${CARGO_TARGET_DIR:-target}")/release/filmcraft-margin}
  if [ -z "${1:-}" ] && windows_target; then bin=${bin%/release/filmcraft-margin}/$CARGO_BUILD_TARGET/release/filmcraft-margin.exe; fi
  [ -f "$bin" ] || { fail "no binary at $bin"; return; }
  echo "binary: $bin"
  local p n total=0 line
  for p in "${PATTERNS[@]}"; do
    n=$(count_symbols "$bin" "$p")
    printf '  %-110s %s\n' "$p" "$n"
    total=$((total + n))
  done
  echo "removed-code symbols found: $total"
  local kept name
  for line in "${KEPT[@]}"; do
    IFS='|' read -r name p <<< "$line"
    n=$(count_symbols "$bin" "$p")
    printf '  kept: %-40s %s\n' "$name" "$n"
    [ "$n" -gt 0 ] || { [ "${COUNTS_ONLY:-0}" = 1 ] || fail "the binary has no symbols for $name, which stays"; }
  done
  if [ "${COUNTS_ONLY:-0}" = 1 ]; then return; fi
  [ "$total" -gt 0 ] && fail "the binary still has symbols of the removed codecs"
  local imports sym
  if windows_target; then
    # The Media Foundation code is in the binary: the AAC decoder, the AAC encoder and the H.264
    # encoder of filmcraft-os-codecs, and the software decoder path of the platform decoder.
    for sym in 'filmcraft_os_codecs.*MfAacDecoder' 'filmcraft_os_codecs.*MfAacEncoder' 'filmcraft_os_codecs.*MfAvcEncoder' '18filmcraft_platform16media_foundation'; do
      n=$(count_symbols "$bin" "$sym")
      if [ "$n" -gt 0 ]; then echo "  has $sym ($n)"; else fail "the binary has no symbols for $sym"; fi
    done
    [ "$FAIL" = 0 ] && echo "symbols: ok"
    return
  fi
  if linux_target; then
    # The GStreamer code is in the binary: the video decoder, the AAC decoder and encoder and the
    # H.264 encoder of filmcraft-os-codecs, and the dlopen loader.
    for sym in 'filmcraft_os_codecs.*3gst.*GstVideoDecoder' 'filmcraft_os_codecs.*3gst.*GstAacDecoder' 'filmcraft_os_codecs.*3gst.*GstAacEncoder' 'filmcraft_os_codecs.*3gst.*GstAvcEncoder' 'libloading'; do
      n=$(count_symbols "$bin" "$sym")
      if [ "$n" -gt 0 ]; then echo "  has $sym ($n)"; else fail "the binary has no symbols for $sym"; fi
    done
    local needed forbidden=${FORBIDDEN_NEEDED:-'libgst|libgobject|libglib|libav(codec|format|util|filter|device)|libsw(resample|scale)|libx26[45]|libfdk-aac|libfaad|libopenh264|libde265|libva[.-]|libcuda|libnvcuvid|libnvidia'}
    needed=$("$(tool readelf)" -d "$bin" 2>/dev/null | grep -E '\(NEEDED\)' | sed -E 's/.*\[(.*)\].*/\1/')
    [ -n "$needed" ] || fail "no NEEDED list in $bin (is it an ELF file, and is readelf or llvm-readelf installed?)"
    echo "  needs: $(echo $needed)"
    if bad=$(grep -E "$forbidden" <<<"$needed"); then
      fail "the binary needs libraries that must be loaded at run time: $(echo $bad)"
    fi
    [ "$FAIL" = 0 ] && echo "symbols: ok"
    return
  fi
  imports=$(nm -u "$bin" 2>/dev/null)
  for sym in VTDecompressionSessionCreate VTCompressionSessionCreate AudioConverterNew; do
    if grep -qE "^ *(U )?_$sym\$" <<<"$imports"; then echo "  imports $sym"; else fail "the binary does not import $sym"; fi
  done
  [ "$FAIL" = 0 ] && echo "symbols: ok"
}

case "${1:-all}" in
  features) check_features ;;
  symbols) check_symbols "${2:-}" ;;
  counts) COUNTS_ONLY=1 check_symbols "${2:-}" ;;
  all) check_features; check_symbols "${2:-}" ;;
  *) echo "usage: $0 features|symbols [binary]|counts [binary]|all [binary]"; exit 2 ;;
esac
exit "$FAIL"
