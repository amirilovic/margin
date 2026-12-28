#!/bin/sh
# Generates the video fixtures for FilmCraft (#109) with Homebrew ffmpeg and, on macOS, afconvert.
# Usage: [SET=sync|trial|all] make_fixtures.sh <output folder>
#   SET=trial  the 60 s drop-run fixtures from the trial (ffmpeg's own AAC)
#   SET=sync   30 s fixtures with sync marks, AAC from Apple's encoder (default)
#   SET=formats  1 s fixtures in the formats the extension does not support (ProRes, DNxHD, DNxHR,
#              E-AC-3 sound, MPEG-2 video) and AC-3 sound, which it does. All but dnxhd.mov are
#              small enough to commit, in fixtures/formats/
# The files stay out of git (see ../.gitignore).
set -eu
SET=${SET:-sync}
FFMPEG=${FFMPEG:-/opt/homebrew/bin/ffmpeg}
FFPROBE=${FFPROBE:-/opt/homebrew/bin/ffprobe}
OUT=${1:?output folder}
mkdir -p "$OUT"
AUDIO='sine=frequency=440:sample_rate=48000'
# testsrc2 plus noise keeps the bitrate realistic: a clean test pattern compresses to almost nothing.
src() { # width height fps
  echo "testsrc2=size=$1x$2:rate=$3:duration=60,noise=alls=20:allf=t+u,format=yuv420p"
}

if [ "$SET" = trial ] || [ "$SET" = all ]; then
# 1080p30 H.264 High, about 10 Mbit/s
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 1920 1080 30)" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libx264 -profile:v high -b:v 10M -maxrate 12M -bufsize 20M -g 60 -pix_fmt yuv420p \
  -c:a aac -b:a 160k -ac 2 -movflags +faststart "$OUT/h264-1080p30.mp4"

# 4K30 H.264 High, about 45 Mbit/s
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 3840 2160 30)" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libx264 -profile:v high -b:v 45M -maxrate 50M -bufsize 90M -g 60 -pix_fmt yuv420p \
  -c:a aac -b:a 160k -ac 2 -movflags +faststart "$OUT/h264-4k30.mp4"

# 1080p30 HEVC Main 10 in .mp4, tagged hvc1, about 15 Mbit/s, as phones record 10-bit (the Linux
# decode tests use it; no 4K in the containers)
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 1920 1080 30),format=yuv420p10le" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libx265 -profile:v main10 -b:v 15M -x265-params "log-level=error:keyint=60" -tag:v hvc1 -pix_fmt yuv420p10le \
  -c:a aac -b:a 160k -ac 2 -movflags +faststart "$OUT/hevc-1080p30-main10.mp4"

# 1080p30 HEVC Main, 8-bit, same settings
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 1920 1080 30)" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libx265 -profile:v main -b:v 15M -x265-params "log-level=error:keyint=60" -tag:v hvc1 -pix_fmt yuv420p \
  -c:a aac -b:a 160k -ac 2 -movflags +faststart "$OUT/hevc-1080p30.mp4"

# 4K30 HEVC Main 10 in .mov, tagged hvc1, about 30 Mbit/s
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 3840 2160 30),format=yuv420p10le" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libx265 -profile:v main10 -b:v 30M -x265-params "log-level=error:keyint=60" -tag:v hvc1 -pix_fmt yuv420p10le \
  -c:a aac -b:a 160k -ac 2 "$OUT/hevc-4k30-main10.mov"

# 1080p30 VP9 in WebM
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 1920 1080 30)" -f lavfi -i "$AUDIO" -t 60 \
  -c:v libvpx-vp9 -b:v 8M -deadline realtime -cpu-used 8 -row-mt 1 -g 60 -pix_fmt yuv420p \
  -c:a libopus -b:a 128k -ac 2 "$OUT/vp9-1080p30.webm"


# Phone-like: 1080p HEVC .mov, 90 degree rotation (display matrix), variable frame rate (every 7th
# frame is dropped, so frame gaps are 1 or 2 frames at 30 fps)
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(src 1080 1920 30)" -f lavfi -i "$AUDIO" -t 60 \
  -vf "select='gt(mod(n,7),3)+lt(mod(n,7),3)'" -fps_mode vfr \
  -c:v libx265 -b:v 12M -x265-params "log-level=error:keyint=60" -tag:v hvc1 -pix_fmt yuv420p \
  -c:a aac -b:a 128k -ac 2 "$OUT/phone-tmp.mov"
"$FFMPEG" -y -hide_banner -loglevel error -display_rotation 90 -i "$OUT/phone-tmp.mov" -c copy "$OUT/phone-hevc-1080p-rot90-vfr.mov"
rm -f "$OUT/phone-tmp.mov"
fi

if [ "$SET" = sync ] || [ "$SET" = all ]; then
# Sync marks: at each whole second a white flash on the picture and a 1 kHz tone, both 100 ms long
# and starting at the same instant. Each file is 30 s.
D=30
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
sync_video() { # width height fps  (testsrc2 plus noise, then the flash on top)
  echo "testsrc2=size=$1x$2:rate=$3:duration=$D,noise=alls=20:allf=t+u,drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:enable='lt(mod(t,1),0.1)',format=yuv420p"
}
sync_wav() { # name rate channels
  "$FFMPEG" -y -hide_banner -loglevel error -f lavfi \
    -i "aevalsrc='0.5*sin(2*PI*1000*t)*lt(mod(t,1),0.1)':s=$2:d=$D" -ac "$3" "$TMP/$1.wav"
}
apple_aac() { # name format(aac|aach) bitrate  -> $TMP/<name>.m4a, Apple's encoder
  afconvert "$TMP/$1.wav" "$TMP/$1.m4a" -f m4af -d "$2" -b "$3"
}
have() { [ -s "$OUT/$1" ] && [ -z "${FORCE:-}" ]; } # FORCE=1 regenerates files that exist
mux() { # video audio out [extra ffmpeg output options]; MUXIN holds input options
  v=$1; a=$2; o=$3; shift 3
  "$FFMPEG" -y -hide_banner -loglevel error ${MUXIN:-} -i "$v" -i "$a" -map 0:v:0 -map 1:a:0 -c copy "$@" "$o"
}

if ! have phone-hevc.mov; then
# phone-hevc.mov: the way a phone records portrait video. The picture is coded 1920x1080 and a
# 90 degree rotation tag turns it into 1080 wide and 1920 high. Variable frame rate around 30 fps
# (every 7th frame is dropped). HEVC Main, hvc1, AAC-LC 44.1 kHz stereo from Apple's encoder.
sync_wav phone 44100 2; apple_aac phone aac 128000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 1080 1920 30),transpose=1" \
  -vf "select='gt(mod(n,7),3)+lt(mod(n,7),3)'" -fps_mode vfr \
  -c:v libx265 -preset fast -b:v 12M -x265-params "log-level=error:keyint=60" -tag:v hvc1 -pix_fmt yuv420p \
  "$TMP/phone-v.mov"
MUXIN="-display_rotation 90" mux "$TMP/phone-v.mov" "$TMP/phone.m4a" "$OUT/phone-hevc.mov"
MUXIN=
fi

if ! have phone-h264.mp4; then
# phone-h264.mp4: 1920x1080 H.264 High, 60 fps, AAC-LC 48 kHz mono
sync_wav ph264 48000 1; apple_aac ph264 aac 96000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 1920 1080 60)" \
  -c:v libx264 -preset fast -profile:v high -b:v 16M -maxrate 20M -bufsize 32M -g 120 -pix_fmt yuv420p "$TMP/ph264-v.mp4"
mux "$TMP/ph264-v.mp4" "$TMP/ph264.m4a" "$OUT/phone-h264.mp4" -movflags +faststart
fi

if ! have camera-h264-4k.mp4; then
# camera-h264-4k.mp4: 3840x2160 H.264 High, 30000/1001 fps, AAC-LC 48 kHz stereo, a timecode track
sync_wav cam4k 48000 2; apple_aac cam4k aac 192000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 3840 2160 30000/1001)" \
  -c:v libx264 -preset fast -profile:v high -b:v 45M -maxrate 50M -bufsize 90M -g 60 -pix_fmt yuv420p \
  "$TMP/cam4k-v.mp4"
mux "$TMP/cam4k-v.mp4" "$TMP/cam4k.m4a" "$OUT/camera-h264-4k.mp4" -timecode 01:00:00:00 -write_tmcd 1 -movflags +faststart
fi

if ! have h264-1080p30-sync.mp4; then
# h264-1080p30-sync.mp4: the S11 drop fixture h264-1080p30 with sync marks. 1920x1080 H.264 High,
# 30 fps, about 10 Mbit/s, AAC-LC 48 kHz stereo from Apple's encoder
sync_wav h1080 48000 2; apple_aac h1080 aac 160000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 1920 1080 30)" \
  -c:v libx264 -preset fast -profile:v high -b:v 10M -maxrate 12M -bufsize 20M -g 60 -pix_fmt yuv420p \
  "$TMP/h1080-v.mp4"
mux "$TMP/h1080-v.mp4" "$TMP/h1080.m4a" "$OUT/h264-1080p30-sync.mp4" -movflags +faststart
fi

if ! have camera-hevc-4k10.mov; then
# camera-hevc-4k10.mov: 3840x2160 HEVC Main 10, 25 fps, AAC-LC 48 kHz stereo
sync_wav cam10 48000 2; apple_aac cam10 aac 192000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 3840 2160 25),format=yuv420p10le" \
  -c:v libx265 -preset superfast -profile:v main10 -b:v 30M -x265-params "log-level=error:keyint=50" \
  -tag:v hvc1 -pix_fmt yuv420p10le "$TMP/cam10-v.mov"
mux "$TMP/cam10-v.mov" "$TMP/cam10.m4a" "$OUT/camera-hevc-4k10.mov"
fi

if ! have heaac-1080p.mp4; then
# heaac-1080p.mp4: 1920x1080 H.264, HE-AAC v1 48 kHz stereo (Apple's encoder, -d aach)
sync_wav heaac 48000 2; apple_aac heaac aach 64000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 1920 1080 30)" \
  -c:v libx264 -preset fast -profile:v high -b:v 10M -g 60 -pix_fmt yuv420p "$TMP/heaac-v.mp4"
mux "$TMP/heaac-v.mp4" "$TMP/heaac.m4a" "$OUT/heaac-1080p.mp4" -movflags +faststart
fi

if ! have camera-h264-422.mov; then
# camera-h264-422.mov: 1920x1080 H.264 High 4:2:2 10-bit, 25 fps, AAC-LC 48 kHz
sync_wav cam422 48000 2; apple_aac cam422 aac 192000
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$(sync_video 1920 1080 25),format=yuv422p10le" \
  -c:v libx264 -preset fast -profile:v high422 -b:v 40M -g 50 -pix_fmt yuv422p10le "$TMP/cam422-v.mov"
mux "$TMP/cam422-v.mov" "$TMP/cam422.m4a" "$OUT/camera-h264-422.mov"
fi
fi

if [ "$SET" = formats ]; then
# 160x90, 10 fps, 1 s. The sound is a 440 Hz sine. ffmpeg's own encoders make these, which is fine
# for fixtures that are only ever opened.
V='testsrc2=size=160x90:rate=10:duration=1,format=yuv420p'
A='sine=frequency=440:sample_rate=48000:duration=1'
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$V" -f lavfi -i "$A" \
  -c:v prores_ks -profile:v standard -pix_fmt yuv422p10le -c:a pcm_s16le -ac 2 "$OUT/prores-422.mov"
# DNxHR needs a frame of about 256x144 or more; 320x180 is the smallest size tried that it takes.
"$FFMPEG" -y -hide_banner -loglevel error \
  -f lavfi -i "testsrc2=size=320x180:rate=10:duration=1,format=yuv422p" -f lavfi -i "$A" \
  -c:v dnxhd -profile:v dnxhr_lb -c:a pcm_s16le -ac 2 "$OUT/dnxhr-lb.mov"
# DNxHD itself has fixed frame sizes, so this one is 1080p and about 5 MB: not committed (it is in .gitignore).
"$FFMPEG" -y -hide_banner -loglevel error \
  -f lavfi -i "testsrc2=size=1920x1080:rate=25:duration=1,format=yuv422p" -f lavfi -i "$A" \
  -c:v dnxhd -b:v 36M -pix_fmt yuv422p -c:a pcm_s16le -ac 2 "$OUT/dnxhd.mov"
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$V" -f lavfi -i "$A" \
  -c:v libx264 -profile:v baseline -g 5 -crf 30 -c:a eac3 -b:a 96k -ac 2 -movflags +faststart "$OUT/eac3.mp4"
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$V" -f lavfi -i "$A" \
  -c:v libx264 -profile:v baseline -g 5 -crf 30 -c:a ac3 -b:a 96k -ac 2 -movflags +faststart "$OUT/ac3.mp4"
"$FFMPEG" -y -hide_banner -loglevel error -f lavfi -i "$V" -f lavfi -i "$A" \
  -c:v mpeg2video -b:v 1M -g 5 -c:a pcm_s16le -ac 2 "$OUT/mpeg2.mov"
fi

for f in "$OUT"/*.mp4 "$OUT"/*.mov "$OUT"/*.webm; do
  [ -e "$f" ] || continue
  echo "== $f ($(du -h "$f" | cut -f1))"
  "$FFPROBE" -v error -show_entries stream=codec_name,profile,width,height,r_frame_rate,avg_frame_rate,pix_fmt,bit_rate,codec_tag_string:stream_side_data=rotation:format=duration,size,bit_rate -of compact "$f"
done
