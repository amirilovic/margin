#!/bin/bash
# Makes the small AAC files `os-codecs/tests/` decode, and the value they are checked against, in
# `os-codecs/tests/data/`. The files are committed, so the tests need neither ffmpeg nor afconvert.
# Run on a Mac with ffmpeg: it uses Apple's `afconvert` for the HE-AAC file, and ffmpeg's own AAC
# encoder and decoder for the rest, so the files are what other software makes.
#
#   he-aac.mp4           1 kHz sine, 0.5 amplitude, 3 s, 48 kHz stereo, HE-AAC at 48 kbps (afconvert)
#   onset.mp4            0.5 s of silence, then a 1 kHz sine of amplitude 0.5, AAC-LC at 128 kbps (afconvert)
#   onset.expected       the first sample at or above 0.2 in magnitude, as ffmpeg decodes onset.mp4
#   surround-5.1.mp4     six sine tones, one per channel in WAV order (ffmpeg)
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
out="$here/os-codecs/tests/data"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

video() { # seconds
  echo "color=c=gray:s=160x90:r=25:d=$1"
}

# HE-AAC
ffmpeg -v error -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*1000*t)|0.5*sin(2*PI*1000*t):s=48000:d=3" "$work/he.wav"
afconvert -f m4af -d aach -b 48000 "$work/he.wav" "$work/he.m4a"
ffmpeg -v error -y -f lavfi -i "$(video 3)" -i "$work/he.m4a" -c:v libx264 -pix_fmt yuv420p -c:a copy -shortest -movflags +faststart -map_metadata -1 "$out/he-aac.mp4"

# onset
ffmpeg -v error -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*1000*(t-0.5))*gte(t\,0.5)|0.5*sin(2*PI*1000*(t-0.5))*gte(t\,0.5):s=48000:d=2.5" "$work/onset.wav"
afconvert -f m4af -d aac -b 128000 "$work/onset.wav" "$work/onset.m4a"
ffmpeg -v error -y -f lavfi -i "$(video 2.5)" -i "$work/onset.m4a" -c:v libx264 -pix_fmt yuv420p -c:a copy -shortest -movflags +faststart -map_metadata -1 "$out/onset.mp4"
ffmpeg -v error -i "$out/onset.mp4" -map 0:a:0 -f f32le -ac 2 -ar 48000 - | python3 -c '
import struct, sys
data = sys.stdin.buffer.read()
samples = struct.unpack("<%df" % (len(data) // 4), data)
left = samples[0::2]
print(next(i for i, v in enumerate(left) if abs(v) >= 0.2))
' > "$out/onset.expected"

# 5.1: the tones of the test are 500 700 900 80 1300 1500 Hz, so the fifth tone is 1300
ffmpeg -v error -y \
  -f lavfi -i "sine=frequency=500:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "sine=frequency=700:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "sine=frequency=900:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "sine=frequency=80:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "sine=frequency=1300:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "sine=frequency=1500:sample_rate=48000:duration=3,volume=2.4" \
  -f lavfi -i "$(video 3)" \
  -filter_complex "[0][1][2][3][4][5]join=inputs=6:channel_layout=5.1:map=0.0-FL|1.0-FR|2.0-FC|3.0-LFE|4.0-BL|5.0-BR[a]" \
  -map "[a]" -map 6:v -c:a aac -b:a 384k -c:v libx264 -pix_fmt yuv420p -shortest -movflags +faststart -map_metadata -1 \
  "$out/surround-5.1.mp4"
ls -l "$out"
