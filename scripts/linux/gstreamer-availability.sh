#!/usr/bin/env bash
# Which GStreamer packages each desktop installs by default, and which of the media formats the
# preview plays with them. It resolves the package transaction of the desktop's default set in a
# container, installs only the GStreamer packages of that transaction, and asks `gst-inspect-1.0`
# which decoders exist. It does not boot a desktop, so a package a user removes later, or an
# installer whose selection differs from the metapackage, is not seen here.
# Output: $LINUX_DEV_OUT/gstreamer/<system>.txt per system, and gstreamer/table.md.
set -uo pipefail
OUT=${LINUX_DEV_OUT:-dist/linux-dev/gstreamer-availability}/gstreamer
mkdir -p "$OUT"
: > "$OUT/rows.txt"

# in_container <name> <image>, with the script on stdin. The script prints one `ROW|...` line.
in_container() {
  local name=$1 image=$2
  echo "== $name ($image)"
  docker run --rm -i "$image" bash -s > "$OUT/$name.txt" 2>&1
  echo "$name: exit $?, $(wc -l < "$OUT/$name.txt") lines"
  grep '^ROW|' "$OUT/$name.txt" | sed "s/^ROW|/$name|/" | tee -a "$OUT/rows.txt"
}

# The checks every system shares, run after the GStreamer packages are installed. $1 is the list
# of packages the transaction held, one per line in $PKGS_FILE.
CHECKS=$(cat <<'SCRIPT'
has_pkg() { grep -Eq "$1" "$PKGS_FILE" && echo yes || echo no; }
has_el() { gst-inspect-1.0 "$1" > /dev/null 2>&1; }
any_el() { for e in "$@"; do has_el "$e" && return 0; done; return 1; }
core=$(gst-inspect-1.0 --version | awk '/GStreamer [0-9]/ {print $2; exit}')
h264=no; any_el avdec_h264 openh264dec && h264=yes
aac=no; any_el avdec_aac faad fdkaacdec && aac=yes
mp4=no; [ $h264 = yes ] && [ $aac = yes ] && has_el qtdemux && mp4=yes
webm=no; has_el vp9dec && has_el opusdec && has_el matroskademux && webm=yes
mp3=no; any_el avdec_mp3 mpg123audiodec mpg123 && mp3=yes
wav=no; has_el wavparse && wav=yes
ogg=no; has_el oggdemux && has_el vorbisdec && ogg=yes
echo "elements: h264=$h264 aac=$aac"
echo "ROW|$core|$(has_pkg "$P_BASE")|$(has_pkg "$P_GOOD")|$(has_pkg "$P_BAD")|$(has_pkg "$P_UGLY")|$(has_pkg "$P_LIBAV")|$(has_pkg "$P_H264")|$mp4|$webm|$mp3|$wav|$ogg"
SCRIPT
)

apt_script() { # <metapackage>
  cat <<SCRIPT
set -u
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq > /dev/null 2>&1
. /etc/os-release
echo "os: \$PRETTY_NAME"
apt-get -s install --install-recommends $1 2> /dev/null | awk '/^Inst / {print \$2}' | grep -E '^(libgst|gstreamer|gir1.2-gst)' | sort -u > /tmp/pkgs.txt
echo "--- GStreamer packages in the transaction of $1:"; cat /tmp/pkgs.txt
export PKGS_FILE=/tmp/pkgs.txt P_BASE='^gstreamer1.0-plugins-base\$' P_GOOD='^gstreamer1.0-plugins-good\$' P_BAD='^gstreamer1.0-plugins-bad\$' P_UGLY='^gstreamer1.0-plugins-ugly\$' P_LIBAV='^gstreamer1.0-libav\$' P_H264='^\$'
apt-get install -y -qq --no-install-recommends gstreamer1.0-tools \$(cat /tmp/pkgs.txt) > /tmp/install.log 2>&1 || tail -20 /tmp/install.log
$CHECKS
SCRIPT
}

fedora_script() { # <environment or group id>
  cat <<SCRIPT
set -u
. /etc/os-release
echo "os: \$PRETTY_NAME"
dnf group install --assumeno --setopt=install_weak_deps=True $1 > /tmp/tx.txt 2>&1
awk '\$2 ~ /^(x86_64|noarch|aarch64)\$/ {print \$1}' /tmp/tx.txt | grep -E '^gstreamer1' | sort -u > /tmp/pkgs.txt
echo "--- GStreamer packages in the transaction of $1:"; cat /tmp/pkgs.txt
export PKGS_FILE=/tmp/pkgs.txt P_BASE='^gstreamer1-plugins-base\$' P_GOOD='^gstreamer1-plugins-good\$' P_BAD='^gstreamer1-plugins-bad-free\$' P_UGLY='^gstreamer1-plugins-ugly' P_LIBAV='^gstreamer1-plugin-libav\$' P_H264='^gstreamer1-plugin-openh264\$'
dnf install -y --setopt=install_weak_deps=False gstreamer1 \$(cat /tmp/pkgs.txt) > /tmp/install.log 2>&1 || tail -20 /tmp/install.log
$CHECKS
SCRIPT
}

apt_script ubuntu-desktop | in_container ubuntu-24.04-gnome ubuntu:24.04
apt_script ubuntu-desktop-minimal | in_container ubuntu-24.04-gnome-minimal ubuntu:24.04
apt_script kubuntu-desktop | in_container kubuntu-24.04-kde ubuntu:24.04
fedora_script workstation-product-environment | in_container fedora-41-gnome fedora:41
fedora_script kde-desktop-environment | in_container fedora-41-kde fedora:41

# The table: system, GStreamer core, the plugin sets, and the formats that play out of the box.
{
  echo "| System | GStreamer | base | good | bad | ugly | libav | openh264 | MP4 H.264 AAC | WebM VP9 Opus | MP3 | WAV | OGG Vorbis |"
  echo "|---|---|---|---|---|---|---|---|---|---|---|---|---|"
  while IFS='|' read -r system core base good bad ugly libav h264 mp4 webm mp3 wav ogg; do
    echo "| $system | $core | $base | $good | $bad | $ugly | $libav | $h264 | $mp4 | $webm | $mp3 | $wav | $ogg |"
  done < "$OUT/rows.txt"
} | tee "$OUT/table.md"
