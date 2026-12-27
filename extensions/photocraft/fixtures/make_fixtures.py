#!/usr/bin/env python3
"""Writes the picture fixtures for screenshots and measurements (#106): photo.png (a 640 by 400
gradient with a few shapes), photo.jpg (the same picture as a JPEG), and big.jpg (a 12 megapixel
JPEG, 4000 by 3000, for open times; not committed).

The JPEG files go through macOS `sips`, because the standard library has no JPEG encoder.
`layered.psd` (a background, a pixel layer, a text layer and an adjustment layer) is written by
the editor's own test: `MARGIN_WRITE_FIXTURES=<dir> cargo test -p photocraft-margin write_fixtures`.

Deterministic: no random numbers, so every run writes the same bytes."""
import struct
import subprocess
import sys
import zlib
from pathlib import Path

out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).parent


def png(path, w, h, pixel):
    rows = b"".join(b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(w)) for y in range(h))

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 6))
        + chunk(b"IEND", b"")
    )


def photo(x, y, w=640, h=400):
    # A sky to ground gradient with a sun and a hill, so a crop and an adjustment show.
    sky = (40 + 120 * y // h, 90 + 100 * y // h, 200 - 60 * y // h)
    if (x - w * 0.7) ** 2 + (y - h * 0.3) ** 2 < (h * 0.12) ** 2:
        return (250, 220, 90)
    if y > h * 0.65 + 40 * ((x / w - 0.4) ** 2) * 4:
        return (50 + x * 60 // w, 120, 60)
    return sky


png(out / "photo.png", 640, 400, photo)
subprocess.run(["sips", "-s", "format", "jpeg", str(out / "photo.png"), "--out", str(out / "photo.jpg")], check=True, capture_output=True)
big = out / "big-source.png"
png(big, 4000, 3000, lambda x, y: photo(x, y, 4000, 3000))
subprocess.run(["sips", "-s", "format", "jpeg", str(big), "--out", str(out / "big.jpg")], check=True, capture_output=True)
big.unlink()
