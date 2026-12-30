#!/usr/bin/env bash
# Really plays the demo of an instance with Quadrant's CLI, in a KWin session
# of its own: without a network, sound, the user's files, or the graphics card.
# It installs the instance first, which takes the network the first time.
# Needs bubblewrap, KWin, Xwayland, FFmpeg, jq and Mesa's software renderer.
# Usage: scripts/launcher-smoke-linux.sh <minecraft> <loader> [zink] [output folder]
# As in: scripts/launcher-smoke-linux.sh latest fabric
# `none` is a loader too. zink needs lavapipe: LAVAPIPE is a folder with its
# library and an lvp.json that describes it.
# DETACH=1 ends the CLI after the start and stops the game from another one.
# INTERRUPT=1 stops it with Ctrl+C in the CLI that plays.
# SMOKE_DATA is where the data is kept, so that the next run downloads less.
set -euo pipefail
if [ $# -lt 2 ]; then
  echo "usage: $0 <minecraft> <loader> [zink] [output folder]" >&2
  exit 2
fi
minecraft=$1 loader=$2; shift 2
graphics=default
if [ "${1:-}" = zink ]; then graphics=zink; shift; fi
cache="${XDG_CACHE_HOME:-$HOME/.cache}/quadrant-launcher"
name="$minecraft-$loader-$graphics"
out=${1:-$cache/screenshots-smoke/$name}
data=${SMOKE_DATA:-$cache/smoke-data}
lavapipe=${LAVAPIPE:-$cache/lavapipe}
mkdir -p "$out" "$data"/{mc,data}
out=$(realpath "$out") data=$(realpath "$data")
rm -f "${out:?}"/{title.png,play.json,play.log,stop.log,game.log,session.log,result}
cd "$(dirname "$0")/.."
cargo build -p quadrant-cli
# Shown without an account that has it.
export QUADRANT_FEATURES=launcher
target=$(cargo metadata --no-deps --format-version 1 | jq -r .target_directory)

quadrantmc() {
  "$target/debug/quadrantmc" --data-dir "$data/data" --keyring-service quadrant-smoke "$@"
}
# Before the first command, which would look for the user's folders.
config="$data/data/config.json"
[ -e "$config" ] || jq -n --arg mc "$data/mc" '{mcFolder: $mc, prismLauncher: false}' >"$config"
id=$(quadrantmc --json instance list | jq -r --arg name "$name" 'map(select(.name == $name))[0].id // empty')
if [ -z "$id" ]; then
  id=$(quadrantmc --json instance create "$name" --minecraft "$minecraft" --loader "$loader" | jq -r .id)
fi
quadrantmc instance set "$id" --max-memory 2048 --graphics "$graphics" --window 1280x720
quadrantmc instance install "$id"
folder=$(quadrantmc instance logs "$id" --folder)
# Without the first questions, and slowly, since the processor draws it.
[ -e "$folder/options.txt" ] ||
  printf 'onboardAccessibility:false\nmaxFps:10\nrenderDistance:2\n' >"$folder/options.txt"

root=$(mktemp -d "${TMPDIR:-/tmp}/quadrant-smoke.XXXXXX"); trap 'rm -rf "${root:?}"' EXIT
cp "$target/debug/quadrantmc" "$root/quadrantmc"
cat >"$root/bus.conf" <<'XML'
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
XML
# An X server with a screen of its own, since KWin takes no pictures without a
# graphics card.
cat >"$root/start" <<'SH'
quadrantmc() {
  /mnt/quadrantmc --data-dir "$DATA" --keyring-service quadrant-smoke "$@"
}
instance() { quadrantmc --json instance show "$ID" | jq -r "$1"; }
Xwayland :7 -geometry 1280x800 -noreset & server=$!
until [ -S /tmp/.X11-unix/X7 ]; do sleep 0.2; done
export DISPLAY=:7 SDL_VIDEO_FORCE_EGL=1
unset WAYLAND_DISPLAY
log="$(quadrantmc instance logs "$ID" --folder)/logs/latest.log"
touch /tmp/started
playing=
if [ -n "$DETACH" ]; then
  quadrantmc --json instance play "$ID" --demo --detach >/mnt/out/play.json 2>/mnt/out/play.log
  echo "play exited with $?" >>/mnt/out/result
else
  quadrantmc --json instance play "$ID" --demo >/mnt/out/play.json 2>/mnt/out/play.log & playing=$!
fi
reached=no
# The sound engine starts with the title screen.
for _ in $(seq 120); do
  sleep 2
  if [ "$log" -nt /tmp/started ] &&
    grep -qE "Sound engine started|OpenAL initialized|Starting up SoundSystem" "$log"; then
    reached=yes; sleep "$SETTLE"; break
  fi
  if [ -n "$playing" ] && ! kill -0 $playing 2>/dev/null; then break; fi
done
ffmpeg -loglevel error -y -f x11grab -video_size 1280x800 -i :7 -frames:v 1 /mnt/out/title.png
libraries=$(cat /proc/$(pgrep -x java)/maps | grep -oE "lib(gallium|vulkan|Vk)[^/]*$" | sort -u | tr '\n' ' ')
echo "draws with: ${libraries:-nothing known}" >>/mnt/out/result
echo "title screen: $reached; state: $(instance .state.kind)" >>/mnt/out/result
if [ -n "$INTERRUPT" ]; then
  # Not the shell around it.
  kill -INT $(ps --ppid $playing -o pid=)
else
  quadrantmc instance stop "$ID" >/mnt/out/stop.log 2>&1
  echo "stop exited with $?" >>/mnt/out/result
fi
if [ -n "$playing" ]; then wait $playing; echo "play exited with $?" >>/mnt/out/result; fi
echo "state after: $(instance .state.kind); played: $(instance .secondsPlayed) s" >>/mnt/out/result
cp "$log" /mnt/out/game.log
kill $server
SH
extra=()
if [ "$graphics" = zink ]; then
  extra=(--ro-bind "$lavapipe" "$lavapipe" --setenv VK_DRIVER_FILES "$lavapipe/lvp.json")
fi
session='kwin_wayland --virtual --width 1280 --height 800 --no-lockscreen --no-global-shortcuts \
  --socket quadrant-smoke-0 --exit-with-session "bash /mnt/start"'
# Its own /dev has no graphics card in it.
bwrap --ro-bind / / --dev /dev --tmpfs /home --dir /home/alex \
  --tmpfs /tmp --perms 1777 --dir /tmp/.X11-unix --tmpfs /run/user --perms 0700 --dir "/run/user/$UID" \
  --tmpfs /mnt --bind "$root" /mnt --dir /mnt/out --bind "$out" /mnt/out \
  --bind "$data" "$data" \
  --die-with-parent --unshare-pid --unshare-net --proc /proc --clearenv \
  --setenv PATH "$PATH" --setenv HOME /home/alex --setenv USER alex --setenv LANG en_US.UTF-8 \
  --setenv XDG_RUNTIME_DIR "/run/user/$UID" --setenv LIBGL_ALWAYS_SOFTWARE 1 --setenv __GLX_VENDOR_LIBRARY_NAME mesa \
  --setenv __EGL_VENDOR_LIBRARY_FILENAMES /usr/share/glvnd/egl_vendor.d/50_mesa.json \
  --setenv QUADRANT_FEATURES launcher --setenv ALSOFT_DRIVERS null --setenv DATA "$data/data" --setenv ID "$id" --setenv DETACH "${DETACH:-}" --setenv INTERRUPT "${INTERRUPT:-}" --setenv SETTLE "${SETTLE:-30}" \
  "${extra[@]}" --chdir /mnt \
  dbus-run-session --config-file=/mnt/bus.conf bash -c "$session" >"$out/session.log" 2>&1 || true
[ -s "$out/result" ] || { tail -30 "$out/session.log"; exit 1; }
cat "$out/result"
# What draws it, in the game's own words. Few versions say it. With Zink,
# Vulkan's libraries are among those it draws with.
grep -hE "INFO|WARN|ERROR" "$out/game.log" | grep -iE "zink|OpenGL|Vulkan|backend" | cut -c -200 | head -5 || true
echo "$out/title.png"
grep -q "title screen: yes; state: running" "$out/result" && ! grep -q "exited with [^0]" "$out/result"
