#!/usr/bin/env bash
# Runs the Windows checks on a Windows 11 VM from the Mac.
#
#   MARGIN_WIN_HOST=user@host scripts/windows/run-on-vm.sh <pr-number> <results-dir>
#
# Needs: MARGIN_WIN_HOST (user@host), ssh and scp, gh, and MARGIN_WIN_KEY (default
# ~/.ssh/id_ed25519). The binaries come from the PR's CI run, never from a build here: the
# D3D11 renderer's shaders are compiled by fxc.exe, which runs only on Windows. Nothing is
# built or installed on the VM. Everything goes into C:\margin-test.
#
# <results-dir> is the folder the output is copied into, for example
# <task>/evidence/vm/2026-12-23.
set -euo pipefail

PR=${1:?usage: run-on-vm.sh <pr-number> <results-dir>}
RESULTS=${2:?usage: run-on-vm.sh <pr-number> <results-dir>}
if [ -z "${MARGIN_WIN_HOST:-}" ]; then
  echo "run-on-vm: set MARGIN_WIN_HOST to the VM's ssh target, for example user@host" >&2
  exit 2
fi
HOST=$MARGIN_WIN_HOST
KEY=${MARGIN_WIN_KEY:-$HOME/.ssh/id_ed25519}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SSH=(ssh -i "$KEY" -o BatchMode=yes -o ConnectTimeout=15 "$HOST")
SCP=(scp -i "$KEY" -o BatchMode=yes -r)
REMOTE='C:\margin-test'
REMOTE_SCP='/C:/margin-test'
STAGE=$(mktemp -d)
trap 'rm -rf -- "${STAGE:?}"' EXIT

# The newest finished CI run of the PR's head commit.
# RUN=<id> uses that run, for one that is still going but has uploaded its artifacts.
head=$(gh pr view "$PR" --json headRefOid --jq .headRefOid)
run=${RUN:-$(gh run list --commit "$head" --workflow ci.yml --json databaseId,status --jq '[.[] | select(.status == "completed")][0].databaseId // empty')}
[ -n "$run" ] || { echo "no finished CI run for $head; wait for CI" >&2; exit 1; }
echo "CI run $run for $head"

gh run download "$run" -n margin-windows-x64 -D "$STAGE/app"
# The product build (release, no capture) is what S1 and S6 start; the capture build is only for
# the checks that need screenshots or scripted steps.
gh run download "$run" -n margin-windows-x64-product -D "$STAGE/product"
mkdir -p "$STAGE/catalog"
for id in figcraft wordcraft gridcraft deckcraft pdfcraft; do
  gh run download "$run" -n "extension-$id-windows-x64" -D "$STAGE/catalog-$id" \
    || echo "no windows-x64 archive of $id in run $run" >&2
done
# Each archive artifact carries its own index.json, so they cannot share a folder. Merge them.
mkdir -p "$STAGE/catalog"
cp "$STAGE"/catalog-*/*.tar.gz "$STAGE/catalog/" 2>/dev/null || true
python3 -I - "$STAGE" <<'PY'
import glob, json, sys
stage = sys.argv[1]
merged = None
for path in sorted(glob.glob(stage + "/catalog-*/index.json")):
    data = json.load(open(path))
    if merged is None:
        merged = data
        continue
    key = "extensions" if isinstance(data, dict) and "extensions" in data else None
    if key:
        merged[key].extend(data[key])
    elif isinstance(data, list):
        merged.extend(data)
if merged is not None:
    json.dump(merged, open(stage + "/catalog/index.json", "w"), indent=2)
PY

# The layout evidence.ps1 expects.
LAYOUT=$STAGE/layout
mkdir -p "$LAYOUT/Margin/catalog" "$LAYOUT/Capture" "$LAYOUT/Fake" "$LAYOUT/scripts"
cp "$STAGE/product/margin.exe" "$LAYOUT/Margin/margin.exe"
cp "$STAGE/app/margin.exe" "$LAYOUT/Capture/margin.exe"
[ -f "$STAGE/app/margin-fake-agent.exe" ] && cp "$STAGE/app/margin-fake-agent.exe" "$LAYOUT/Fake/"
cp "$STAGE"/catalog/*.tar.gz "$LAYOUT/Margin/catalog/" 2>/dev/null || true
"$ROOT/scripts/windows/bundled-extensions.sh" "$LAYOUT/Margin"
cp "$ROOT/scripts/windows/evidence.ps1" "$LAYOUT/scripts/"
[ -d "$ROOT/scripts/windows/fixtures" ] && cp -R "$ROOT/scripts/windows/fixtures" "$LAYOUT/scripts/"

echo "copying to $HOST"
"${SSH[@]}" "if (Test-Path '$REMOTE') { Remove-Item -Recurse -Force '$REMOTE' }; New-Item -ItemType Directory '$REMOTE' | Out-Null"
"${SCP[@]}" "$LAYOUT"/. "$HOST:$REMOTE_SCP/"

# ssh runs in session 0, where windows and screenshots are black. A scheduled task with an
# Interactive logon principal runs in the logged-in user's session.
USER_NAME=${HOST%@*}
"${SSH[@]}" "Unregister-ScheduledTask -TaskName MarginEvidence -Confirm:\$false -ErrorAction SilentlyContinue; \
\$a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -ExecutionPolicy Bypass -Command \"& $REMOTE\\scripts\\evidence.ps1 -Root $REMOTE -Out $REMOTE\\out *> $REMOTE\\evidence-run.log\"'; \
\$p = New-ScheduledTaskPrincipal -UserId '$USER_NAME' -LogonType Interactive -RunLevel Limited; \
Register-ScheduledTask -TaskName MarginEvidence -Action \$a -Principal \$p | Out-Null; \
Start-ScheduledTask -TaskName MarginEvidence"

echo "waiting for the run (up to 40 minutes)"
for _ in $(seq 1 240); do
  if "${SSH[@]}" "Test-Path '$REMOTE\\out\\done'" | grep -q True; then break; fi
  sleep 10
done

mkdir -p "$RESULTS"
"${SCP[@]}" "$HOST:$REMOTE_SCP/out/." "$RESULTS/" || true
"${SCP[@]}" "$HOST:$REMOTE_SCP/evidence-run.log" "$RESULTS/" || true
"${SSH[@]}" "Unregister-ScheduledTask -TaskName MarginEvidence -Confirm:\$false -ErrorAction SilentlyContinue" || true
if [ -f "$RESULTS/results.json" ]; then
  jq -r 'to_entries[] | "\(.key): \(.value.result) \(.value.note)"' "$RESULTS/results.json"
else
  echo "no results.json; see $RESULTS/evidence-run.log" >&2
  exit 1
fi
