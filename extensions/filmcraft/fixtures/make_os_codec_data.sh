#!/bin/bash
# Makes the small AAC files `os-codecs/tests/` decode, and the value they are checked against, in
# `os-codecs/tests/data/`. The files are committed, so the tests need neither ffmpeg nor afconvert.
# Run on a Mac with ffmpeg: it uses Apple's `afconvert` for the HE-AAC file, and ffmpeg's own AAC
# encoder and decoder for the rest, so the files are what other software makes.
#
#   he-aac.mp4           1 kHz sine, 0.5 amplitude, 3 s, 48 kHz stereo, HE-AAC at 48 kbps (afconvert)
#   onset.mp4            0.5 s of silence, then a 1 kHz sine of amplitude 0.5, AAC-LC at 128 kbps (afconvert)
#   onset.expected       the first sample at or above 0.2 in magnitude, as ffmpeg decodes onset.mp4
#   tail.mp4             48 480 frames (not a multiple of 1024) of a 1 kHz sine at 0.5 that runs to the last
#                        sample, 48 kHz stereo AAC-LC (ffmpeg), with a short H.264 track
#   tail.expected        where tail.mp4's sound ends as ffmpeg decodes it: the index of the last sample
#                        above 1e-3 in magnitude, plus one, counted after the 1024 priming samples
#                        the edit list skips. FilmCraft's reader skips the priming but does not cut
#                        the end by the edit list's duration, so the decoded tail of the last unit
#                        counts (48 620, where ffmpeg's own end cut gives 48 480)
#   tail.last.f32        the last 1024 frames of the left channel as ffmpeg decodes the file's access
#                        units with the edit list ignored (little-endian f32), for the unit-for-unit check
#   surround-5.1.mp4     six sine tones, one per channel in WAV order (ffmpeg)
#   h264-bframes.mp4     H.264 High with B-frames and 3 reference frames, 60 frames at 30 fps (libx264)
#   hevc-main.mp4        HEVC Main, 60 frames, B-frames (libx265)
#   hevc-main10.mp4      HEVC Main 10, 60 frames, B-frames (libx265)
#                        all three are 160x90 test patterns with noise, a few tens of kilobytes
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

# tail: the sound runs to the last sample, and its length is not a multiple of 1024
ffmpeg -v error -y -f lavfi -i "aevalsrc=0.5*sin(2*PI*1000*t)|0.5*sin(2*PI*1000*t):s=48000:d=1.01" -c:a aac -b:a 128k "$work/tail.m4a"
ffmpeg -v error -y -f lavfi -i "$(video 1.01)" -i "$work/tail.m4a" -c:v libx264 -pix_fmt yuv420p -c:a copy -movflags +faststart -map_metadata -1 "$out/tail.mp4"
ffmpeg -v error -y -ignore_editlist 1 -i "$out/tail.mp4" -map 0:a:0 -f f32le -ac 2 -ar 48000 - | python3 -c '
import struct, sys
data = sys.stdin.buffer.read()
left = struct.unpack("<%df" % (len(data) // 4), data)[0::2]
print(max(i for i, v in enumerate(left) if abs(v) > 1e-3) + 1 - 1024)
' > "$out/tail.expected"
ffmpeg -v error -y -ignore_editlist 1 -i "$out/tail.mp4" -map 0:a:0 -f f32le -ac 2 -ar 48000 - | python3 -c '
import struct, sys
data = sys.stdin.buffer.read()
left = struct.unpack("<%df" % (len(data) // 4), data)[0::2]
sys.stdout.buffer.write(struct.pack("<1024f", *left[-1024:]))
' > "$out/tail.last.f32"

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


# video for the GStreamer decoder tests: reordering, 8-bit and 10-bit
pattern() { echo "testsrc2=size=160x90:rate=30:duration=2,noise=alls=12:allf=t+u,format=yuv420p"; }
ffmpeg -v error -y -f lavfi -i "$(pattern)" -c:v libx264 -profile:v high -pix_fmt yuv420p -g 20 -bf 3 -refs 3 -crf 26 -movflags +faststart -map_metadata -1 -fflags +bitexact -flags:v +bitexact "$out/h264-bframes.mp4"
ffmpeg -v error -y -f lavfi -i "$(pattern)" -c:v libx265 -profile:v main -pix_fmt yuv420p -tag:v hvc1 -crf 28 -x265-params "log-level=error:keyint=20:bframes=3" -movflags +faststart -map_metadata -1 -fflags +bitexact "$out/hevc-main.mp4"
ffmpeg -v error -y -f lavfi -i "$(pattern),format=yuv420p10le" -c:v libx265 -profile:v main10 -pix_fmt yuv420p10le -tag:v hvc1 -crf 28 -x265-params "log-level=error:keyint=20:bframes=3" -movflags +faststart -map_metadata -1 -fflags +bitexact "$out/hevc-main10.mp4"
# what ffmpeg decodes: one checksum per picture (`.crc`, `-f framecrc`, pts and Adler-32 in presentation
# order), and the raw planes of pictures 0, 30 and 59 (`.ref`) for the decoders that are not bit exact
for name in h264-bframes hevc-main hevc-main10; do
  ffmpeg -v error -i "$out/$name.mp4" -an -f framecrc - | grep -v '^#' | awk -F', *' '{print $3, $6}' > "$out/$name.crc"
  fmt=yuv420p; [ "$name" = hevc-main10 ] && fmt=yuv420p10le
  ffmpeg -v error -y -i "$out/$name.mp4" -vf "select='eq(n,0)+eq(n,30)+eq(n,59)'" -fps_mode passthrough -f rawvideo -pix_fmt $fmt "$out/$name.ref"
done
ls -l "$out"
