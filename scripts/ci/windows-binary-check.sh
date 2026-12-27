#!/usr/bin/env bash
# Checks Windows executables before they ship: every imported DLL must be one a stock Windows 11
# has, and the product exe must use the GUI subsystem (no console window).
#
#   scripts/ci/windows-binary-check.sh [--gui] <exe>...
#
# --gui     also require the GUI subsystem
# The allowlist is below. The Visual C++ runtime (vcruntime140, msvcp140) is not on it: the
# binaries link it statically (.cargo/config.toml). Add a DLL only when Windows 11 ships it.
# bash 3.2 safe (the Mac runs it too).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)

gui=0
if [ "${1:-}" = "--gui" ]; then gui=1; shift; fi
[ $# -gt 0 ] || { echo "usage: windows-binary-check.sh [--gui] <exe>..." >&2; exit 2; }

PY=python3
command -v python3 >/dev/null 2>&1 || PY=python
ALLOWED=" kernel32.dll kernelbase.dll user32.dll gdi32.dll gdi32full.dll advapi32.dll shell32.dll
 ole32.dll oleaut32.dll combase.dll shcore.dll comctl32.dll comdlg32.dll crypt32.dll bcrypt.dll
 ncrypt.dll ntdll.dll ws2_32.dll mswsock.dll iphlpapi.dll userenv.dll secur32.dll rpcrt4.dll
 d3d11.dll d3d12.dll dxgi.dll d3dcompiler_47.dll dwmapi.dll dcomp.dll d2d1.dll dwrite.dll
 uxtheme.dll imm32.dll winmm.dll version.dll setupapi.dll cfgmgr32.dll propsys.dll shlwapi.dll
 winhttp.dll wininet.dll mf.dll mfplat.dll mfreadwrite.dll mfcore.dll dxva2.dll evr.dll
 ucrtbase.dll powrprof.dll wtsapi32.dll opengl32.dll avrt.dll dbghelp.dll winspool.drv
 bcryptprimitives.dll gdiplus.dll icuuc.dll uiautomationcore.dll mmdevapi.dll prntvpt.dll windows.data.pdf.dll wintrust.dll netapi32.dll sensapi.dll cryptbase.dll dnsapi.dll normaliz.dll winusb.dll pdh.dll psapi.dll "

ALLOWED=$(printf '%s' "$ALLOWED" | tr '\n' ' ')
fail=0
for exe in "$@"; do
  line=$("$PY" -I "$HERE/pe_imports.py" "$exe") || { fail=1; continue; }
  kind=${line#*subsystem=}; kind=${kind%% *}
  imports=${line#*imports=}
  bad=""
  IFS=','
  for dll in $imports; do
    case $dll in
      "") ;;
      api-ms-win-*|ext-ms-win-*) ;;
      *) case "$ALLOWED" in *" $dll "*) ;; *) bad="$bad $dll" ;; esac ;;
    esac
  done
  unset IFS
  echo "$exe: subsystem=$kind"
  echo "$exe: imports=$imports"
  if [ -n "$bad" ]; then
    echo "FAIL $exe imports DLLs that a stock Windows 11 does not ship:$bad" >&2
    fail=1
  fi
  if [ "$gui" = 1 ] && [ "$kind" != gui ]; then
    echo "FAIL $exe uses the $kind subsystem, not the GUI subsystem (a console window opens)" >&2
    fail=1
  fi
done
exit $fail
