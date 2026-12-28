#!/usr/bin/env bash
# FilmCraft's Linux package and tests on the runner, as the linux-extension job runs them (#109).
#   S2   scripts/ci/linux-extension.sh filmcraft (clippy, tests, package, check.sh, binary check),
#        the archive's file list, and the NEEDED list of the binary (no codec library). The time
#        of the step is recorded against the 90 minute limit of the job.
#   S14a every test of the extension with FILMCRAFT_EXPECT_GST=1 and the full packages.txt set.
#   S14b the same tests after gstreamer1.0-libav and gstreamer1.0-plugins-ugly are removed, with
#        FILMCRAFT_EXPECT_GST unset. The tests print "GStreamer on this machine: <state>".
# Results: $LINUX_DEV_OUT/results.txt, one "pass|fail <id> <note>" line each.
# sessions: x11
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
cd "$ROOT"
export CARGO_TERM_COLOR=never

started=$(date +%s)
if scripts/ci/linux-extension.sh filmcraft > "$OUT/s2-extension.log" 2>&1; then
  pass S2-job "scripts/ci/linux-extension.sh filmcraft exited 0 in $(($(date +%s) - started)) s"
elif grep -q 'newer than 2.35' "$OUT/s2-extension.log" && ! grep -qE '^(error|test .* FAILED)' "$OUT/s2-extension.log"; then
  # Only the glibc ceiling failed: the job builds on ubuntu-22.04, and a binary built here is newer.
  pass S2-job "everything before the glibc 2.35 check passed; this runner's binary needs newer glibc, which the ubuntu-22.04 job is there to catch"
else
  tail -n 40 "$OUT/s2-extension.log" >&2
  fail S2-job "scripts/ci/linux-extension.sh filmcraft failed (see s2-extension.log)"
fi
grep -h 'GStreamer on this machine' "$OUT/s2-extension.log" | sort -u | sed 's/^/  state during S2: /' | tee -a "$RES"

version=$(jq -r .version extensions/filmcraft/margin-extension.json)
archive=$(ls dist/catalog/filmcraft-*-linux-x64.tar.gz 2> /dev/null | head -n1)
if [ -n "$archive" ]; then
  tar -tzf "$archive" | sort > "$OUT/s2-archive-files.txt"
  extra=$(grep -Ev '^(\./)?(margin-extension\.json|bin/filmcraft-margin|bin/?|licenses/.*|[^/]*\.(png|svg|md|txt|json))?$' "$OUT/s2-archive-files.txt" || true)
  if [ -z "$extra" ]; then pass S2-archive "$(basename "$archive") holds $(wc -l < "$OUT/s2-archive-files.txt") files, none beyond the manifest and the binary"
  else fail S2-archive "unexpected files: $(echo "$extra" | tr '\n' ' ')"; fi
  case $(basename "$archive") in
    "filmcraft-$version-linux-x64.tar.gz") pass S2-name "archive name carries version $version" ;;
    *) fail S2-name "archive is $(basename "$archive"), manifest says $version" ;;
  esac
else
  fail S2-archive "no filmcraft-*-linux-x64.tar.gz in dist/catalog"
fi
bin=extensions/filmcraft/target/debug/filmcraft-margin
if [ -x "$bin" ]; then
  readelf -d "$bin" | grep NEEDED | tee "$OUT/s2-needed.txt"
  bad=$(grep -Ei 'libgst|libgobject|libglib|libav|libsw|libx26[45]|libfdk-aac|libfaad|libopenh264|libde265|libva|libcuda|libnvcuvid' "$OUT/s2-needed.txt" || true)
  if [ -z "$bad" ]; then pass S2-needed "readelf -d names no codec library"; else fail S2-needed "$bad"; fi
else
  fail S2-needed "no $bin"
fi

tests() { # <log name> [env words]
  local name=$1
  shift
  (cd extensions/filmcraft && env "$@" cargo test --locked -- --nocapture) > "$OUT/$name.log" 2>&1
}
gst_state() { grep -h 'GStreamer on this machine' "$OUT/$1.log" | sort -u | head -n2 | tr '\n' ' '; }
summary() { grep -h '^test result' "$OUT/$1.log" | awk '{p+=$4; f+=$6} END {print p " passed, " f " failed"}'; }

if tests s14a FILMCRAFT_EXPECT_GST=1; then pass S14a "EXPECT_GST=1, full package set: $(summary s14a); $(gst_state s14a)"
else fail S14a "EXPECT_GST=1: $(summary s14a) (see s14a.log)"; grep -E '^test .* FAILED|panicked' "$OUT/s14a.log" | head -n 10; fi

sudo apt-get remove -y gstreamer1.0-libav gstreamer1.0-plugins-ugly > "$OUT/remove-libav-ugly.log" 2>&1
rm -rf "$HOME/.cache/gstreamer-1.0"
{
  for e in avdec_h264 avdec_h265 avdec_aac x264enc openh264dec openh264enc; do
    printf '%s: ' "$e"; gst-inspect-1.0 "$e" > /dev/null 2>&1 && echo yes || echo no
  done
} | tee "$OUT/s14b-elements.txt"
if tests s14b FILMCRAFT_EXPECT_GST=; then pass S14b "EXPECT_GST unset, libav and ugly removed: $(summary s14b); $(gst_state s14b)"
else fail S14b "EXPECT_GST unset: $(summary s14b) (see s14b.log)"; grep -E '^test .* FAILED|panicked' "$OUT/s14b.log" | head -n 10; fi
echo "elapsed $(($(date +%s) - started)) s" | tee -a "$RES"
