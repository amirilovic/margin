#!/bin/sh
# Makes the small committed fixture the editor and chat tests open: `small.mp4`, 2 seconds of
# H.264 (160x90, 30 fps) and AAC (44.1 kHz stereo sine). Needs ffmpeg. The output is committed,
# so tests never run this.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ffmpeg -y -loglevel error \
  -f lavfi -i "testsrc2=size=160x90:rate=30:duration=2" \
  -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=2" \
  -c:v libx264 -profile:v baseline -pix_fmt yuv420p -g 15 -crf 28 \
  -c:a aac -b:a 64k -ac 2 \
  -movflags +faststart -map_metadata -1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact \
  "$here/small.mp4"
ls -l "$here/small.mp4"

# `small.jpg` (a 160x90 still) and `small.mp3` (one second of a 440 Hz sine, mono, 32 kbit/s),
# which the import tests use beside `small.mp4`.
ffmpeg -y -loglevel error \
  -f lavfi -i "testsrc2=size=160x90:rate=1:duration=1" -frames:v 1 -q:v 8 -map_metadata -1 \
  "$here/small.jpg"
ffmpeg -y -loglevel error \
  -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=1" \
  -c:a libmp3lame -b:a 32k -ac 1 -map_metadata -1 -write_xing 0 -id3v2_version 0 \
  "$here/small.mp3"
