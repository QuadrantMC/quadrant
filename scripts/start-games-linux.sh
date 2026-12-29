#!/usr/bin/env bash
# Really starts demos of the game that the launcher's test has installed, one
# after the other, in a KWin session of its own: without a network, sound, the
# user's files, or the graphics card. Needs bubblewrap, KWin, Xwayland,
# FFmpeg and Mesa's software renderer.
# Usage: scripts/start-games-linux.sh <output folder> <loader:minecraft>...
# As in fabric:26.4.1, or none:1.21.1 without a loader. Install them first:
#   cargo test -p quadrant-core --features launcher --test launcher_loaders -- --ignored
set -euo pipefail
mkdir -p "$1"
out=$(realpath "$1"); shift
cd "$(dirname "$0")/.."
test=$(cargo test -p quadrant-core --features launcher --test launcher_loaders --no-run --message-format json |
  sed -n 's/.*"executable":"\([^"]*launcher_loaders[^"]*\)".*/\1/p')
games="${XDG_CACHE_HOME:-$HOME/.cache}/quadrant-launcher/install-test"
root=$(mktemp -d "${TMPDIR:-/tmp}/quadrant-games.XXXXXX"); trap 'rm -rf "$root"' EXIT
cp "$test" "$root/test"
cat >"$root/bus.conf" <<'XML'
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
XML
# An X server with a screen of its own, since KWin takes no pictures without a
# graphics card.
cat >"$root/start" <<'SH'
Xwayland :7 -geometry 1280x800 -noreset & server=$!
until [ -S /tmp/.X11-unix/X7 ]; do sleep 0.2; done
env -u WAYLAND_DISPLAY DISPLAY=:7 SDL_VIDEO_FORCE_EGL=1 /mnt/test --ignored --exact --nocapture games_start
kill $server
SH
session='kwin_wayland --virtual --width 1280 --height 800 --no-lockscreen --no-global-shortcuts \
  --socket quadrant-games-0 --exit-with-session "bash /mnt/start"'
# Its own /dev has no graphics card in it.
bwrap --ro-bind / / --dev /dev --tmpfs /home --dir /home/alex \
  --bind "$games" /home/alex/.cache/quadrant-launcher/install-test \
  --tmpfs /tmp --perms 1777 --dir /tmp/.X11-unix --tmpfs /run/user --perms 0700 --dir /run/user/$UID \
  --tmpfs /mnt --bind "$root" /mnt --dir /mnt/out --bind "$out" /mnt/out \
  --die-with-parent --unshare-pid --unshare-net --proc /proc --clearenv \
  --setenv PATH "$PATH" --setenv HOME /home/alex --setenv USER alex --setenv LANG en_US.UTF-8 \
  --setenv XDG_RUNTIME_DIR "/run/user/$UID" --setenv LIBGL_ALWAYS_SOFTWARE 1 --setenv __GLX_VENDOR_LIBRARY_NAME mesa \
  --setenv __EGL_VENDOR_LIBRARY_FILENAMES /usr/share/glvnd/egl_vendor.d/50_mesa.json \
  --setenv ALSOFT_DRIVERS null \
  --setenv QUADRANT_TEST_GAMES "$*" --setenv QUADRANT_TEST_OUTPUT /mnt/out --chdir /mnt \
  dbus-run-session --config-file=/mnt/bus.conf bash -c "$session" >"$out/session.log" 2>&1 || true
grep -E "^test |has sound|: (None|Some)|didn't start|panicked" "$out/session.log" || tail -30 "$out/session.log"
