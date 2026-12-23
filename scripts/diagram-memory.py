#!/usr/bin/env python3
"""Measures the memory Markdown diagrams use, in a real Margin window (release build).

  scripts/diagram-memory.py <work-dir> [--app <margin binary>] [--only a|b|control] [--warm]
                            [--bundled <dir>] [--steps scroll,theme,edit,close]

Needs a release build with the capture feature:
  cargo build --release --features capture -p margin

It writes the fixtures into <work-dir> (fixture A is large.md from gen-inputs.py, fixture B is
large-distinct.md, the control is fixture A with every mermaid fence turned into a text fence)
and runs the app once per fixture with a fresh MARGIN_HOME. Each run opens the file, scrolls
from the top to the bottom and back, switches the theme 10 times, edits one diagram 50 times
and closes the tab. The `mem:` capture steps write <work-dir>/<name>/mem.jsonl, plus the
footprint and vmmap output for each sample in <work-dir>/<name>/mem.jsonl.d/.

The first launch of a Margin version compiles the 22 MB Mermaid module and the allocator keeps
that memory, so a fresh MARGIN_HOME measures a cold start. --warm opens each file once first.

The extension folder is <bundled>/markdown/1.0.0, made from extensions/markdown (build its
.wasm files first, see extensions/markdown/build.sh).
"""
import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCROLL_EVENTS = int(os.environ.get("DM_SCROLL_EVENTS", 400))
SCROLL_STEP = 1500
EDITS = int(os.environ.get("DM_EDITS", 50))
SWITCHES = 10


def steps_for(kinds, has_diagrams):
    s = ["wait:9000", "mem:open"]
    if "scroll" in kinds:
        for direction, name in ((-1, "down"), (1, "up")):
            for i in range(1, SCROLL_EVENTS + 1):
                s.append(f"scroll:700,450,0,{direction * SCROLL_STEP}")
                s.append("wait:120")
                if i % 50 == 0:
                    s.append(f"mem:scroll-{name}-{i}")
        s += ["wait:3000", "mem:scrolled"]
    if "theme" in kinds:
        for i in range(1, SWITCHES + 1):
            s += [f"set:theme={'dark' if i % 2 else 'light'}", "wait:2500"]
            if i in (1, 2, 5, 10):
                s.append(f"mem:theme-{i}")
    if "edit" in kinds and has_diagrams:
        s += ["mdcode:d0", "wait:1500", "mem:edit-0"]
        for i in range(1, EDITS + 1):
            # One newline before the diagram adds a distinct source each time. The steps are trimmed,
            # so a space would be lost.
            s += ["mdtype:\\n", "wait:700"]
            if i in (1, 10, 25, 50):
                s.append(f"mem:edit-{i}")
    s.append("mem:before-close")
    if "close" in kinds:
        s += ["action:close", "wait:5000", "mem:after-close"]
    s.append("quit")
    return ";".join(s)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("work")
    ap.add_argument("--app", default=str(ROOT / "target/release/margin"))
    ap.add_argument("--bundled")
    ap.add_argument("--only", choices=["a", "b", "control"])
    ap.add_argument("--warm", action="store_true",
                    help="open the file once first, so the compiled-module cache in MARGIN_HOME "
                         "is warm, as it is from the second launch on")
    ap.add_argument("--steps", default="scroll,theme,edit,close")
    args = ap.parse_args()
    work = Path(args.work).resolve()
    work.mkdir(parents=True, exist_ok=True)
    subprocess.run([sys.executable, str(ROOT / "spikes/component/scripts/gen-inputs.py"),
                    str(work / "inputs"), "--distinct-diagrams"], check=True)
    inputs = work / "inputs"
    control = inputs / "large-control.md"
    control.write_text((inputs / "large.md").read_text().replace("```mermaid", "```text"))
    bundled = Path(args.bundled) if args.bundled else work / "bundled"
    if not args.bundled:
        target = bundled / "markdown/1.0.0"
        target.mkdir(parents=True, exist_ok=True)
        ext = ROOT / "extensions/markdown"
        for name in ("margin-extension.json", "markdown.wasm", "mermaid.wasm"):
            shutil.copy(ext / name, target / name)
    runs = {"a": inputs / "large.md", "b": inputs / "large-distinct.md", "control": control}
    for name, path in runs.items():
        if args.only and args.only != name:
            continue
        run = work / name
        shutil.rmtree(run, ignore_errors=True)
        (run / "home").mkdir(parents=True)
        env = dict(os.environ,
                   MARGIN_HOME=str(run / "home"),
                   MARGIN_BUNDLED_EXTENSIONS_DIR=str(bundled),
                   MARGIN_MEM_OUT=str(run / "mem.jsonl"),
                   MARGIN_CAPTURE=steps_for(args.steps.split(","), name != "control"))
        if args.warm and name != "control":
            subprocess.run([args.app, str(path)], env=dict(env, MARGIN_CAPTURE="wait:9000;quit"),
                           stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT, timeout=300)
        log = (run / "app.log").open("w")
        print(f"running {name}: {path}", flush=True)
        subprocess.run([args.app, str(path)], env=env, stdout=log, stderr=subprocess.STDOUT,
                       timeout=3600)


if __name__ == "__main__":
    main()
