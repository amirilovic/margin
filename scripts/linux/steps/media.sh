#!/usr/bin/env bash
# Audio and video previews on Linux through GStreamer, against the capture build in this session.
# It writes sample files with gst-launch-1.0 (nothing large is committed), opens each in Margin,
# and writes $LINUX_DEV_OUT/results.txt, one "pass|fail <id> <note>" line each:
#   S1  MP4 (H.264, AAC), WebM (VP9, Opus), MP3, WAV and OGG: duration, size, play, pause, seek,
#       mute and the video frame, with screenshots at 0 s and after the seek. The two
#       screenshots must differ (seek-not-drawn), so a seek that moves nothing on screen fails.
#   CHECK clippy and the workspace tests (scripts/ci/linux-core.sh check).
#   S3  libgstreamer-1.0.so.0 hidden: Margin starts and shows the card; ldd lists no GStreamer.
#   S2  gstreamer1.0-libav removed (last, it changes the machine): the MP4 shows the card.
# No sound card and no hardware decoder are used: audio goes to a fakesink (MARGIN_AUDIO_SINK).
# sessions: wayland
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${LINUX_DEV_OUT:?run this through dev.sh}
BIN=$ROOT/dist/capture/margin
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && scripts/ci/linux-core.sh build) || { echo "media: the capture build failed" >&2; exit 1; }
fi

# Clippy and every test of the workspace first (the same as the core step's check), so one run
# covers the GStreamer back end's lint and unit tests too.
CHECK_OK=yes
(cd "$ROOT" && scripts/ci/linux-core.sh check) > "$OUT/check.log" 2>&1 || CHECK_OK=no
tail -5 "$OUT/check.log"

WORK=$(mktemp -d)
HIDDEN=""
restore() { [ -z "$HIDDEN" ] || sudo mv "$HIDDEN.hidden" "$HIDDEN"; rm -rf -- "${WORK:?}"; }
trap restore EXIT
RES=$OUT/results.txt
: > "$RES"
pass() { echo "pass $1 $2" | tee -a "$RES"; }
fail() { echo "fail $1 $2" | tee -a "$RES"; }
export MARGIN_HOME=$WORK/home MARGIN_AUDIO_SINK=fake RUST_LOG=info
mkdir -p "$MARGIN_HOME"
printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
if "$ROOT/scripts/windows/bundled-extensions.sh" "$WORK/bundled" > "$OUT/bundled.log" 2>&1; then
  export MARGIN_BUNDLED_EXTENSIONS_DIR=$WORK/bundled/extensions
  # The released Media extension has the old manifest; its module is the same, so this branch's
  # manifest (WebM and Ogg playable) goes over it.
  find "$WORK/bundled" -path '*/media/*' -name margin-extension.json -exec cp "$ROOT/extensions/media/margin-extension.json" {} \;
else
  echo "media: no bundled extensions (see bundled.log)" | tee -a "$RES"
fi

{
  echo "== GStreamer"
  gst-launch-1.0 --version
  for e in avdec_h264 avdec_aac vp9dec opusdec mpg123audiodec avdec_mp3 vorbisdec x264enc; do
    printf '%s: ' "$e"; gst-inspect-1.0 "$e" > /dev/null 2>&1 && echo yes || echo no
  done
} | tee "$OUT/gstreamer.txt"
GST_VERSION=$(gst-launch-1.0 --version | awk '/GStreamer [0-9]/ {print $2; exit}')
echo "gstreamer $GST_VERSION" >> "$RES"
if [ "$CHECK_OK" = yes ]; then pass CHECK "clippy and the workspace tests passed"; else fail CHECK "clippy or a test failed (see check.log)"; fi

# Four seconds of each format: 320x240 test video at 25 fps, a test tone.
V="videotestsrc num-buffers=100 ! video/x-raw,width=320,height=240,framerate=25/1"
A="audiotestsrc num-buffers=172 ! audioconvert"
gen() { # <file> <pipeline>
  eval "gst-launch-1.0 -q $2 ! filesink location=$WORK/$1" > "$OUT/gen-$1.log" 2>&1 || true
}
gen a.wav "$A ! wavenc"
gen a.ogg "$A ! vorbisenc ! oggmux"
gen a.mp3 "$A ! lamemp3enc ! xingmux"
[ -s "$WORK/a.mp3" ] || gen a.mp3 "$A ! lamemp3enc"
gst-launch-1.0 -q $V ! x264enc ! h264parse ! mux. $A ! avenc_aac ! aacparse ! mux. mp4mux name=mux ! filesink location="$WORK/a.mp4" > "$OUT/gen-a.mp4.log" 2>&1 || true
gst-launch-1.0 -q $V ! vp9enc deadline=1 cpu-used=8 ! mux. audiotestsrc num-buffers=200 samplesperbuffer=960 ! audio/x-raw,rate=48000 ! audioconvert ! opusenc ! mux. webmmux name=mux ! filesink location="$WORK/a.webm" > "$OUT/gen-a.webm.log" 2>&1 || true
ls -l "$WORK"/a.* | tee "$OUT/samples.txt"

# run <name> <seconds> <steps...>: the capture build with these steps, until it quits.
run() {
  local name=$1 limit=$2 steps
  shift 2
  steps=$(IFS=';'; echo "$*")
  # A fresh data folder for each run, so no tab of an earlier run comes back.
  rm -rf "$MARGIN_HOME"; mkdir -p "$MARGIN_HOME"
  printf '{"pi_setup_offered":true}\n' > "$MARGIN_HOME/settings.json"
  MARGIN_CAPTURE=$steps timeout "$limit" "$BIN" > "$OUT/$name.out" 2>&1
}
field() { jq -r "$2" "$1" 2> /dev/null; }
near() { awk -v a="$1" -v b="$2" -v t="$3" 'BEGIN { d = a - b; if (d < 0) d = -d; exit !(d <= t) }'; }

# S1: one run per format.
for f in a.mp4 a.webm a.mp3 a.wav a.ogg; do
  n=${f#a.}
  if [ ! -s "$WORK/$f" ]; then fail "S1-$n" "no sample file (see gen-$f.log)"; continue; fi
  steps=("open:$WORK/$f" wait:3500 "preview:$OUT/$n-0.json" "shot:$OUT/$n-0.png")
  video=no; case $n in mp4|webm) video=yes ;; esac
  [ $video = no ] || steps+=("vframe:$OUT/$n-0-frame.png")
  steps+=(seek:2 wait:1500 "preview:$OUT/$n-seek.json" "shot:$OUT/$n-seek.png")
  [ $video = no ] || steps+=("vframe:$OUT/$n-seek-frame.png")
  steps+=(play wait:1200 "preview:$OUT/$n-play.json" play wait:300 mute wait:300 "preview:$OUT/$n-mute.json" quit)
  run "s1-$n" 120 "${steps[@]}" || { fail "S1-$n" "the capture run did not finish (see s1-$n.out)"; continue; }
  bad=""
  [ "$(field "$OUT/$n-0.json" .status)" = Ready ] || bad="$bad status=$(field "$OUT/$n-0.json" .status)"
  dur=$(field "$OUT/$n-0.json" .duration)
  near "${dur:-0}" 4 0.3 || bad="$bad duration=$dur"
  if [ $video = yes ]; then
    [ "$(field "$OUT/$n-0.json" '.pixelSize | join("x")')" = 320x240 ] || bad="$bad size=$(field "$OUT/$n-0.json" '.pixelSize')"
    [ "$(field "$OUT/$n-0.json" .hasFrame)" = true ] || bad="$bad no-frame-at-0"
    [ -s "$OUT/$n-0-frame.png" ] || bad="$bad no-frame-png"
    [ -s "$OUT/$n-seek-frame.png" ] || bad="$bad no-seek-frame-png"
  fi
  near "$(field "$OUT/$n-seek.json" .position)" 2 0.4 || bad="$bad seek-position=$(field "$OUT/$n-seek.json" .position)"
  ! cmp -s "$OUT/$n-0.png" "$OUT/$n-seek.png" || bad="$bad seek-not-drawn"
  [ "$(field "$OUT/$n-seek.json" .playing)" = false ] || bad="$bad playing-after-seek"
  [ "$(field "$OUT/$n-play.json" .playing)" = true ] || bad="$bad did-not-play"
  pos=$(field "$OUT/$n-play.json" .position)
  awk -v p="${pos:-0}" 'BEGIN { exit !(p > 2.3) }' || bad="$bad position-after-play=$pos"
  [ "$(field "$OUT/$n-mute.json" .playing)" = false ] || bad="$bad did-not-pause"
  [ "$(field "$OUT/$n-mute.json" .muted)" = true ] || bad="$bad did-not-mute"
  if [ -z "$bad" ]; then
    pass "S1-$n" "duration ${dur}s, play/pause/seek/mute ok$( [ $video = yes ] && echo ", frame $(field "$OUT/$n-0.json" '.pixelSize | join("x")')")"
  else
    fail "S1-$n" "$bad (see $n-*.json and s1-$n.out)"
  fi
  grep -m1 'GStreamer .* opened a file' "$OUT/s1-$n.out" | sed "s/^/  log $n: /" | tee -a "$RES"
done

# S3: the GStreamer library hidden from the loader.
bin_libs=$(ldd "$BIN")
if grep -Eq 'libgst|libgstreamer' <<< "$bin_libs"; then fail S3-ldd "the binary lists a GStreamer library"; else pass S3-ldd "ldd lists no GStreamer library"; fi
lib=$(ldconfig -p | awk '/libgstreamer-1.0.so.0 / {print $NF; exit}')
if [ -n "$lib" ] && [ -s "$WORK/a.mp4" ]; then
  sudo mv "$lib" "$lib.hidden" && HIDDEN=$lib
  run s3 90 "open:$WORK/a.mp4" wait:3000 "preview:$OUT/s3.json" "shot:$OUT/s3.png" quit || true
  sudo mv "$HIDDEN.hidden" "$HIDDEN" && HIDDEN=""
  st=$(field "$OUT/s3.json" .status)
  if [[ "$st" == Failed* ]] && grep -q 'is not installed' <<< "$st"; then
    pass S3 "started without libgstreamer, the card says: $st"
  else
    fail S3 "status after hiding libgstreamer: $st (see s3.out)"
  fi
else
  fail S3 "no libgstreamer-1.0.so.0 to hide, or no mp4"
fi

# S2: the libav plugin set removed. H.264 and AAC then have no decoder.
sudo apt-get remove -y gstreamer1.0-libav > "$OUT/remove-libav.log" 2>&1
rm -rf "$HOME/.cache/gstreamer-1.0"
gst-inspect-1.0 avdec_h264 > /dev/null 2>&1 && echo "media: avdec_h264 is still there" | tee -a "$RES"
run s2 90 "open:$WORK/a.mp4" wait:3500 "preview:$OUT/s2.json" "shot:$OUT/s2.png" quit || true
st=$(field "$OUT/s2.json" .status)
if [[ "$st" == Failed* ]] && grep -q 'sudo apt install' <<< "$st"; then
  pass S2 "the MP4 shows the card, which says: $st"
else
  fail S2 "status without libav: $st (see s2.out)"
fi
