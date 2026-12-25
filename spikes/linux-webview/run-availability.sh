#!/usr/bin/env bash
# S8: is WebKitGTK 4.1 in each desktop's default package set, and which version does each system
# offer? It resolves package metadata in containers. It does not boot a desktop, so a package a
# user removes later, or an installer that differs from the metapackage, is not seen here.
# Output goes to $LINUX_DEV_OUT/availability/<system>.txt, with a one-line verdict per system in
# $LINUX_DEV_OUT/availability/summary.txt.
set -uo pipefail
OUT=${LINUX_DEV_OUT:-dist/linux-dev/webkitgtk-availability}/availability
mkdir -p "$OUT"
: > "$OUT/summary.txt"

# in_container <name> <image> <script on stdin>
in_container() {
  local name=$1 image=$2
  echo "== $name ($image)"
  docker run --rm -i "$image" bash -s > "$OUT/$name.txt" 2>&1
  local rc=$?
  echo "$name: exit $rc, $(wc -l < "$OUT/$name.txt") lines"
  grep -E '^(VERDICT|VERSION|PACKAGE)' "$OUT/$name.txt" | sed "s/^/$name: /" | tee -a "$OUT/summary.txt"
}

apt_script() { # <metapackage> [extra packages to install first]
  cat <<SCRIPT
set -u
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq > /dev/null 2>&1
. /etc/os-release
echo "os: \$PRETTY_NAME"
echo "--- apt-cache depends --recurse --important $1 (Depends and PreDepends only)"
apt-cache depends --recurse --important --no-conflicts --no-breaks --no-replaces --no-enhances $1 2> /dev/null | grep -i 'webkit2gtk\|webkitgtk' | sort -u
echo "--- apt-get -s install $1 (with Recommends, what the installer's default selection pulls in)"
apt-get -s install --install-recommends $1 2> /dev/null | grep -i '^Inst .*webkit' | sort -u
echo "--- apt-get -s install --no-install-recommends $1"
apt-get -s install --no-install-recommends $1 2> /dev/null | grep -i '^Inst .*webkit' | sort -u
echo "--- offered"
apt-cache policy libwebkit2gtk-4.1-0 | sed -n '1,3p'
apt-cache show libwebkit2gtk-4.1-0 2> /dev/null | grep -m1 '^Package:' | sed 's/^/PACKAGE /'
apt-cache policy libwebkit2gtk-4.1-0 | awk '/Candidate:/ {print "VERSION " \$2}'
if apt-get -s install --install-recommends $1 2> /dev/null | grep -qi '^Inst libwebkit2gtk-4.1-0 '; then
  echo "VERDICT in the default install: yes (libwebkit2gtk-4.1-0 is pulled in by $1 with Recommends)"
else
  echo "VERDICT in the default install: no ($1 does not pull libwebkit2gtk-4.1-0)"
fi
SCRIPT
}

fedora_script() { # <group id>
  cat <<SCRIPT
set -u
. /etc/os-release
echo "os: \$PRETTY_NAME"
echo "--- dnf group info $1"
dnf group info $1 2>&1 | head -60
echo "--- dnf group install --assumeno $1 (default and mandatory packages, weak dependencies on)"
dnf group install --assumeno --setopt=install_weak_deps=True $1 > /tmp/tx.txt 2>&1
grep -i 'webkit' /tmp/tx.txt | sort -u
echo "--- offered"
dnf repoquery --latest-limit=1 --queryformat '%{name} %{version}-%{release}' webkit2gtk4.1 2> /dev/null | head -3
dnf repoquery --latest-limit=1 --queryformat 'VERSION %{version}-%{release}' webkit2gtk4.1 2> /dev/null | head -1
echo "PACKAGE webkit2gtk4.1"
if grep -qi 'webkit2gtk4.1' /tmp/tx.txt; then
  echo "VERDICT in the default install: yes (webkit2gtk4.1 is in the transaction for $1)"
else
  echo "VERDICT in the default install: no (webkit2gtk4.1 is not in the transaction for $1; \$(grep -c . /tmp/tx.txt) lines of dnf output)"
fi
SCRIPT
}

# Ubuntu and Kubuntu, 24.04, and 22.04 for the runner's other image.
apt_script ubuntu-desktop | in_container ubuntu-24.04-gnome ubuntu:24.04
apt_script kubuntu-desktop | in_container ubuntu-24.04-kde ubuntu:24.04
apt_script ubuntu-desktop | in_container ubuntu-22.04-gnome ubuntu:22.04
apt_script libwebkit2gtk-4.1-0 | in_container debian-12-package debian:12
# Debian 12's desktop task, for the "default" question.
cat <<'SCRIPT' | in_container debian-12-gnome debian:12
set -u
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq > /dev/null 2>&1
apt-get install -y -qq tasksel > /dev/null 2>&1
echo "--- tasksel gnome-desktop (simulated)"
tasksel --task-packages gnome-desktop 2> /dev/null | head -5
apt-get -s install --install-recommends task-gnome-desktop 2> /dev/null | grep -i '^Inst .*webkit' | sort -u
apt-cache policy libwebkit2gtk-4.1-0 | awk '/Candidate:/ {print "VERSION " $2}'
echo "PACKAGE libwebkit2gtk-4.1-0"
if apt-get -s install --install-recommends task-gnome-desktop 2> /dev/null | grep -qi '^Inst libwebkit2gtk-4.1-0 '; then
  echo "VERDICT in the default install: yes"
else
  echo "VERDICT in the default install: no"
fi
SCRIPT

# Fedora 41 Workstation (GNOME) and KDE Plasma.
fedora_script workstation-product-environment | in_container fedora-41-gnome fedora:41
fedora_script kde-desktop-environment | in_container fedora-41-kde fedora:41

# Packages only: openSUSE Tumbleweed and Arch.
cat <<'SCRIPT' | in_container opensuse-tumbleweed opensuse/tumbleweed
set -u
zypper --non-interactive --quiet refresh > /dev/null 2>&1
zypper --non-interactive se -s libwebkit2gtk-4_1-0 webkit2gtk4_1-devel 2>&1 | head -12
zypper --non-interactive info libwebkit2gtk-4_1-0 2>&1 | awk '/^Version/ {print "VERSION " $3}'
echo "PACKAGE libwebkit2gtk-4_1-0"
echo "VERDICT package metadata only"
SCRIPT
cat <<'SCRIPT' | in_container arch archlinux
set -u
pacman -Sy --noconfirm > /dev/null 2>&1
pacman -Si webkit2gtk-4.1 2>&1 | grep -E '^(Name|Version|Repository)'
pacman -Si webkit2gtk-4.1 2>&1 | awk '/^Version/ {print "VERSION " $3}'
echo "PACKAGE webkit2gtk-4.1"
echo "VERDICT package metadata only"
SCRIPT

echo "== summary"
cat "$OUT/summary.txt"
