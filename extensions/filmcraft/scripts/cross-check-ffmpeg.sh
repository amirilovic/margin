#!/bin/bash
# Decodes what the system AAC encoder writes with ffmpeg and checks channel order, level and
# samples. Run it by hand on a Mac with ffmpeg and keep the output (the task folder holds the one
# for each change to os-codecs). CI does not run it: the tests in os-codecs/tests need no ffmpeg.
set -euo pipefail
cd "$(dirname "$0")/.."
ffmpeg -version | head -1
cargo run --release -p filmcraft-os-codecs --example cross_check
