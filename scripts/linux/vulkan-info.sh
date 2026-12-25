#!/usr/bin/env bash
# Prints the graphics stack this session offers: the Vulkan driver (lavapipe expected), the Mesa
# version, three Vulkan extensions GPUI and the media code care about, and the GL renderer.
# Run it inside scripts/linux/session.sh for the GL line.
set -uo pipefail

echo "== Vulkan"
if ! command -v vulkaninfo > /dev/null 2>&1; then
  echo "vulkaninfo is not installed"
  exit 1
fi
summary=$(vulkaninfo --summary 2>&1) || true
echo "$summary" | grep -E 'deviceName|driverName|driverInfo|apiVersion|deviceType' | sed 's/^[[:space:]]*/  /'
driver=$(echo "$summary" | awk -F= '/driverName/ {gsub(/[[:space:]]/, "", $2); print $2; exit}')
echo "Vulkan driver: ${driver:-none}"
case ${driver:-} in
  llvmpipe) echo "  (lavapipe, the software Vulkan driver)" ;;
  "") echo "  no Vulkan driver found" ;;
esac

mesa=$(dpkg-query -W -f='${Version}' libgl1-mesa-dri 2> /dev/null || true)
echo "Mesa version: ${mesa:-unknown (libgl1-mesa-dri is not installed)}"

full=$(vulkaninfo 2>&1) || true
for ext in VK_KHR_external_memory_fd VK_EXT_external_memory_dma_buf VK_EXT_image_drm_format_modifier; do
  if [[ $full == *"$ext"* ]]; then
    echo "$ext: present"
  else
    echo "$ext: absent"
  fi
done

echo "== GL"
gl=""
if [ -n "${DISPLAY:-}" ] && command -v glxinfo > /dev/null 2>&1; then
  gl=$(glxinfo -B 2>&1 | grep -E 'OpenGL renderer string' || true)
fi
if [ -z "$gl" ] && command -v eglinfo > /dev/null 2>&1; then
  platform=surfaceless
  [ -z "${WAYLAND_DISPLAY:-}" ] || platform=wayland
  egl=$(EGL_PLATFORM=$platform eglinfo -B 2>&1 || true)
  gl=$(grep -iE 'renderer( string)?:' <<< "$egl" | head -n1 || true)
  if [ -z "$gl" ] && [ "$platform" = wayland ]; then
    # Mesa 23.2 on ubuntu-22.04 cannot initialise EGL against the pixman compositor; the surfaceless
    # platform still reports the same software renderer.
    platform=surfaceless
    egl=$(EGL_PLATFORM=surfaceless eglinfo -B 2>&1 || true)
    gl=$(grep -iE 'renderer( string)?:' <<< "$egl" | head -n1 || true)
  fi
  if [ -z "$gl" ]; then
    echo "eglinfo ($platform) printed no renderer; its output:"
    echo "$egl" | head -n 15 | sed 's/^/  /'
  fi
elif [ -z "$gl" ]; then
  echo "neither glxinfo (needs DISPLAY) nor eglinfo is available"
fi
echo "GL renderer: ${gl:-unknown}"
