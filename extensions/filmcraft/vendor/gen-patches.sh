#!/bin/bash
# Regenerates the "Diff" blocks of PATCHES.md: for each patch, the change its commit made to the
# vendored sources, and the line counts. The commit for a patch is found by its subject. The first
# vendoring commit holds FilmCraft v0.21.1's and craft-libs' sources unchanged, so each diff is
# exactly what that patch changed. Patches 1 to 18 were squashed into one commit on main, so their
# blocks are kept as they are when their commits are not in the history, and so are the blocks of any
# patch squashed into main later (19 to 23 and Linux's, 24 and up). Run from anywhere.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
exec python3 - <<'PY'
import re, subprocess

P = "extensions/filmcraft/vendor/PATCHES.md"
PATCHES = [
    ("craft-video: h264-parse", "1"),
    ("craft-audio: aac-header", "2"),
    ("filmcraft-codecs: software-h264", "3"),
    ("filmcraft-export: software-h264", "4"),
    ("filmcraft-platform: vt-require-hardware", "5"),
    ("Vendor: Margin's defaults", "6"),
    ("filmcraft-ui-egui: embedded mode", "7"),
    ("filmcraft-export: cancelled export removes its file", "8"),
    ("filmcraft-export: refuses an output that is one of its inputs", "9"),
    ("filmcraft-ui-egui: no demo project button in embedded mode", "10"),
    ("filmcraft-ui-egui: embedded mode reports a failed job in the status line", "11"),
    ("craft-video: prores-decode", "12"),
    ("filmcraft-codecs: prores and dnx features", "13"),
    ("filmcraft-export: prores and dnx features", "14"),
    ("craft-audio: eac3-decode", "15"),
    ("filmcraft-export: Format::compiled", "16"),
    ("filmcraft-ui-egui: render and ingest commands", "17"),
    ("Vendor: the removed codecs are off by default", "18"),
    ("filmcraft-platform: HybridDecoder::with_fallback", "19"),
    ("filmcraft-platform: mf-software-decode", "20"),
    ("filmcraft-export: register_format_gate", "21"),
    ("filmcraft-codecs: HostAacDecoder::lag", "22"),
    ("Vendor: mf-software-decode is on by default", "23"),
    ("filmcraft-platform: register_software_fallback", "24"),
    ("filmcraft-ui-egui: Properties values stay clear of the keyframe navigator", "25"),
    ("filmcraft-codecs: HostAacDecoder::flush", "26"),
    ("filmcraft-ui-egui: a strip shows the running exports with Cancel in embedded mode", "27"),
    ("filmcraft-ui-egui: the Project panel and an Import button in embedded mode", "28"),
]

def git(*a):
    return subprocess.run(["git", *a], check=True, capture_output=True, text=True).stdout

text = open(P).read()
for subject, n in PATCHES:
    sha = git("log", "--format=%H", "-1", "--fixed-strings", f"--grep={subject}").strip()
    if not sha:
        # A patch squashed into one commit on main has no commit of its own any more, so its diff
        # block stays as it is. A patch that never had a block is an error.
        if f"<!-- patch {n} -->" in text and "<!-- end patch {n} -->".format(n=n) in text:
            continue
        raise SystemExit(f"no commit for patch {n}: {subject}")
    paths = ["extensions/filmcraft/vendor"]
    stat = git("show", "--numstat", "--format=", sha, "--", *paths).strip().splitlines()
    add = sum(int(l.split("\t")[0]) for l in stat if l.split("\t")[0].isdigit())
    dele = sum(int(l.split("\t")[1]) for l in stat if l.split("\t")[1].isdigit())
    diff = git("show", "--format=", "--no-color", sha, "--", *paths).replace("extensions/filmcraft/vendor/", "")
    block = f"<!-- patch {n} -->\nChanged: {len(stat)} files, +{add} -{dele} lines.\n\n```diff\n{diff}```\n<!-- end patch {n} -->"
    text, count = re.subn(rf"<!-- patch {n} -->.*?<!-- end patch {n} -->", lambda m: block, text, flags=re.S)
    if count != 1:
        raise SystemExit(f"PATCHES.md has no marker for patch {n}")
open(P, "w").write(text)
PY
