#!/usr/bin/env bash
# Puts a PR's Windows build on the VM for trying by hand, in C:\Margin (not C:\margin-test, which
# run-on-vm.sh clears), with a desktop shortcut, and checks that it starts.
#
#   MARGIN_WIN_HOST=user@host scripts/windows/install-on-vm.sh <pr-number>
#
# Needs MARGIN_WIN_HOST, ssh, scp, gh and jq, and MARGIN_WIN_KEY (default ~/.ssh/id_ed25519).
# START=0 skips starting the app.
# The files come from the PR's newest CI run that has the artifacts; nothing is built here or on
# the VM. Layout: C:\Margin\Margin\margin.exe and C:\Margin\catalog (the extension archives and an
# index.json), which is where the app looks for its catalog.
set -euo pipefail

PR=${1:?usage: install-on-vm.sh <pr-number>}
if [ -z "${MARGIN_WIN_HOST:-}" ]; then
  echo "install-on-vm: set MARGIN_WIN_HOST to the VM's ssh target, for example user@host" >&2
  exit 2
fi
HOST=$MARGIN_WIN_HOST
KEY=${MARGIN_WIN_KEY:-$HOME/.ssh/id_ed25519}
SSH=(ssh -i "$KEY" -o BatchMode=yes -o ConnectTimeout=15 "$HOST")
SCP=(scp -i "$KEY" -o BatchMode=yes -r)
USER_NAME=${HOST%@*}
STAGE=$(mktemp -d)
trap 'rm -rf -- "${STAGE:?}"' EXIT

# Another person at the console would lose the session if the scheduled task starts the app.
echo "sessions on the VM:"
"${SSH[@]}" "query user" || true

run=${RUN:-}
if [ -z "$run" ]; then
  head=$(gh pr view "$PR" --json headRefOid --jq .headRefOid)
  run=$(gh run list --commit "$head" --workflow ci.yml --json databaseId --jq '.[0].databaseId // empty')
fi
[ -n "$run" ] || { echo "no CI run found; set RUN=<run id>" >&2; exit 1; }
echo "CI run $run"

gh run download "$run" -n margin-windows-x64 -D "$STAGE/app"
mkdir -p "$STAGE/layout/Margin" "$STAGE/layout/catalog"
cp "$STAGE/app/margin.exe" "$STAGE/layout/Margin/margin.exe"
echo '{"catalogVersion":1,"extensions":[]}' > "$STAGE/layout/catalog/index.json"
for id in figcraft wordcraft gridcraft deckcraft pdfcraft; do
  if gh run download "$run" -n "extension-$id-windows-x64" -D "$STAGE/ext-$id" 2>/dev/null; then
    cp "$STAGE/ext-$id"/*.tar.gz "$STAGE/layout/catalog/"
    jq -s '{catalogVersion: .[0].catalogVersion, extensions: ((.[0].extensions + .[1].extensions) | sort_by(.id))}' \
      "$STAGE/layout/catalog/index.json" "$STAGE/ext-$id/index.json" > "$STAGE/index.tmp"
    mv "$STAGE/index.tmp" "$STAGE/layout/catalog/index.json"
  else
    echo "no windows-x64 archive of $id in run $run" >&2
  fi
done

"${SSH[@]}" "Get-Process margin -ErrorAction SilentlyContinue | Stop-Process -Force; if (Test-Path C:\\Margin) { Remove-Item -Recurse -Force C:\\Margin }; New-Item -ItemType Directory C:\\Margin | Out-Null"
"${SCP[@]}" "$STAGE/layout"/. "$HOST:/C:/Margin/"

# The shortcut on the user's desktop.
"${SSH[@]}" "\$s = (New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Desktop') + '\\Margin.lnk'); \$s.TargetPath = 'C:\\Margin\\Margin\\margin.exe'; \$s.WorkingDirectory = 'C:\\Margin\\Margin'; \$s.Save()"
# With START=0 the app is not started (someone may be connected, and a start opens a window in
# their session). Otherwise it starts through a scheduled task in the logged-in session.
if [ "${START:-1}" = 0 ]; then
  "${SSH[@]}" "Get-ChildItem C:\\Margin -Recurse -File | Select-Object @{n='Path';e={\$_.FullName}}, Length, @{n='Sha256';e={(Get-FileHash \$_.FullName).Hash}} | Format-Table -AutoSize -Wrap | Out-String -Width 200"
  exit 0
fi
"${SSH[@]}" "Unregister-ScheduledTask -TaskName MarginStart -Confirm:\$false -ErrorAction SilentlyContinue; \
\$a = New-ScheduledTaskAction -Execute 'C:\\Margin\\Margin\\margin.exe' -WorkingDirectory 'C:\\Margin\\Margin'; \
\$p = New-ScheduledTaskPrincipal -UserId '$USER_NAME' -LogonType Interactive -RunLevel Limited; \
Register-ScheduledTask -TaskName MarginStart -Action \$a -Principal \$p | Out-Null; Start-ScheduledTask -TaskName MarginStart"
sleep 20
"${SSH[@]}" "Get-Process margin -ErrorAction SilentlyContinue | Select-Object Id, MainWindowTitle, Responding | Format-Table -AutoSize | Out-String; Unregister-ScheduledTask -TaskName MarginStart -Confirm:\$false"
