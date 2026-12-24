#!/usr/bin/env bash
# Checks that Quadrant's Linux packages install over the Tauri app's the way
# the Tauri updater installs them: `dpkg -i`, `rpm -U`, or the new AppImage
# written over the old one. Each runs in its own Docker container, with the
# Tauri app from its real release and no recommended packages, so a dependency
# the Tauri app doesn't bring shows up as a failure. Then the app has to open
# its window on a virtual X11 display.
#
#   takeover-linux.sh <dir with the new .deb, .rpm and .AppImage>
#
# TAURI_VERSION picks the Tauri release to update from.
set -euo pipefail

tauri_version="${TAURI_VERSION:-27.1.0-preview.7}"
packages="$(cd "$1" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/tauri" "$work/new"
releases="https://github.com/QuadrantMC/quadrant/releases/download/v$tauri_version"
for file in "Quadrant_${tauri_version}_amd64.deb" "Quadrant-$tauri_version-1.x86_64.rpm" "Quadrant_${tauri_version}_amd64.AppImage"; do
  curl --proto '=https' --retry 5 --fail --location --silent --show-error -o "$work/tauri/tauri.${file##*.}" "$releases/$file"
done
for kind in deb rpm AppImage; do
  files=("$packages"/*."$kind")
  [ ${#files[@]} -eq 1 ] && [ -f "${files[0]}" ] || { echo "expected one .$kind in $packages" >&2; exit 1; }
  cp "${files[0]}" "$work/new/new.$kind"
done

cat > "$work/launch.sh" <<'IN'
# launch.sh <command...>: the window opens, and the app is still up later.
mkdir -p /tmp/data /tmp/mc
Xvfb :9 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
export DISPLAY=:9
(dbus-run-session -- timeout 20 "$@" --debug --noupdater --data-dir /tmp/data --mc-folder /tmp/mc >/tmp/app.log 2>&1; echo $? >/tmp/code) &
window=
for _ in $(seq 15); do
  sleep 1
  if xwininfo -root -tree 2>/dev/null | grep '"Quadrant"'; then window=yes; break; fi
done
while [ ! -s /tmp/code ]; do sleep 1; done
# 124: `timeout` ended it, so it hadn't crashed or quit.
if [ -z "$window" ] || [ "$(cat /tmp/code)" != 124 ]; then
  echo "FAILED: no window, or the app ended with $(cat /tmp/code)"
  grep -av dispatch_call /tmp/app.log | tail -30
  exit 1
fi
echo "ok: the app opens its window"
IN

cat > "$work/deb.sh" <<'IN'
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends /p/tauri/tauri.deb >/dev/null 2>&1
echo "Tauri: $(dpkg-query -W quadrant)"
dpkg -i /p/new/new.deb
dpkg-query -W -f '${Status}\n' quadrant | grep -x 'install ok installed'
[ ! -e /usr/lib/Quadrant ] && [ ! -e /usr/share/applications/Quadrant.desktop ]
[ "$(find /usr/share/applications -iname '*quadrant*' | wc -l)" = 1 ]
quadrantmc --version
echo "ok: dpkg -i installs over the Tauri app"
apt-get install -y -qq --no-install-recommends xvfb x11-utils dbus ca-certificates >/dev/null 2>&1
sh /p/launch.sh quadrant_next
IN

cat > "$work/rpm.sh" <<'IN'
set -e
dnf install -y -q --setopt=install_weak_deps=False /p/tauri/tauri.rpm >/dev/null 2>&1
echo "Tauri: $(rpm -q quadrant)"
# rpm 6 refuses unsigned packages, the Tauri app's own included.
rpm -U --nosignature /p/new/new.rpm
[ "$(rpm -q quadrant | wc -l)" = 1 ] && [ ! -e /usr/share/applications/Quadrant.desktop ]
quadrantmc --version
echo "ok: rpm -U installs over $(rpm -q quadrant)"
dnf install -y -q --setopt=install_weak_deps=False xorg-x11-server-Xvfb xwininfo dbus-daemon >/dev/null 2>&1
sh /p/launch.sh quadrant_next
IN

cat > "$work/appimage.sh" <<'IN'
set -e
export DEBIAN_FRONTEND=noninteractive APPIMAGE_EXTRACT_AND_RUN=1
apt-get update -qq >/dev/null
# What a desktop has and an AppImage doesn't carry: the graphics stack.
apt-get install -y -qq --no-install-recommends xvfb x11-utils dbus ca-certificates libegl1 libgl1 libgl1-mesa-dri libwayland-client0 libwayland-egl1 file >/dev/null 2>&1
cp /p/tauri/tauri.AppImage /tmp/Quadrant.AppImage
cat /p/new/new.AppImage > /tmp/Quadrant.AppImage
chmod +x /tmp/Quadrant.AppImage
sh /p/launch.sh /tmp/Quadrant.AppImage
IN

failed=0
run() {
  echo "== $1 on $2"
  timeout 600 docker run --rm -v "$work:/p:ro" "$2" sh "/p/$1.sh" || { echo "FAILED: $1 on $2"; failed=1; }
}
run deb ubuntu:24.04
run deb debian:trixie-slim
run rpm fedora:latest
run appimage ubuntu:24.04
exit "$failed"
