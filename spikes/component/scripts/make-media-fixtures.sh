#!/bin/bash
# Generates the media inputs for the spike into <out-dir> (not committed):
#   big.mp4    1920x1080 H.264 with AAC audio, 300 s, about 1.1 GB, a keyframe every 2 s (over 1 GB)
#   big.png    4000x3000 test picture
# Needs ffmpeg with h264_videotoolbox (macOS).
set -euo pipefail
OUT=${1:?usage: make-media-fixtures.sh <out-dir>}
mkdir -p "$OUT"
ffmpeg -v error -y -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi -i sine=frequency=440:sample_rate=44100 \
  -t 300 -c:v h264_videotoolbox -b:v 200M -g 60 -c:a aac -shortest "$OUT/big.mp4"
ffmpeg -v error -y -f lavfi -i testsrc2=size=4000x3000 -frames:v 1 "$OUT/big.png"
ls -l "$OUT"
