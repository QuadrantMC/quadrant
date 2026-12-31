#!/usr/bin/env bash
# Linux's perf.ps1: builds a release binary with the `perf` feature, writes a
# sandbox (scripts/sandbox.sh), runs the scenarios and prints the median of
# each statistic over the runs. Results land in perf-log/runs/<time>-<sandbox>-<scenario>:
# a JSON file per scenario and summary.txt.
#
#   scripts/perf.sh                       # every scenario, 5 runs, large sandbox
#   scripts/perf.sh -s scroll-modpacks -n 3 -b small
#
# The app runs in a KWin session of its own, on the real graphics card but with
# no screen, so nothing of the user's is read, changed or shown and no real
# input reaches it. Needs bubblewrap and KWin; the scenario `search` also needs
# the network.
set -euo pipefail
usage() {
  cat <<'TEXT'
scripts/perf.sh [options]
  -s, --scenario <name>    one scenario, or all (the default)
  -n, --runs <n>           how often each one runs (5)
  -b, --sandbox <size>     large (the default) or small
  -d, --display <w>x<h>    the display in device pixels (yours, or 2560x1440)
  -S, --scale <factor>     its scale (yours, or 1)
  -r, --rate <Hz>          the refresh rate to keep up with (yours, or 120)
  -o, --out <folder>       where the results go
  -v, --visible            maximized on your own desktop, for a final check:
                           keep the mouse and the keyboard off it
      --profile            adds where the time went to the JSON files, which
                           makes the frames slower
TEXT
}
scenario=all runs=5 sandbox=large display="" scale="" rate="" out="" visible="" features=perf
while [ $# -gt 0 ]; do
  case "$1" in
    -v | --visible) visible=1 ;;
    --profile) features=perf-profile ;;
    -h | --help) usage; exit ;;
    -s | --scenario | -n | --runs | -b | --sandbox | -d | --display | -S | --scale | -r | --rate | -o | --out)
      [ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; }
      case "$1" in
        -s | --scenario) scenario=$2 ;;
        -n | --runs) runs=$2 ;;
        -b | --sandbox) sandbox=$2 ;;
        -d | --display) display=$2 ;;
        -S | --scale) scale=$2 ;;
        -r | --rate) rate=$2 ;;
        -o | --out) out=$2 ;;
      esac
      shift ;;
    *) usage >&2; exit 2 ;;
  esac
  shift
done
case "$sandbox" in large | small) ;; *) echo "a sandbox is large or small, not $sandbox" >&2; exit 2 ;; esac

# The display in use, so the numbers are those of the size the app has there.
my_display="" my_scale="" my_rate=""
if command -v kscreen-doctor >/dev/null && command -v jq >/dev/null; then
  mine='[.outputs[] | select(.enabled)] | min_by(.priority) | . as $o | .modes[]
    | select(.id == $o.currentModeId) | "\(.size.width)x\(.size.height) \($o.scale) \(.refreshRate)"'
  read -r my_display my_scale my_rate < <(timeout 5 kscreen-doctor -j 2>/dev/null | jq -r "$mine" 2>/dev/null) || true
fi
display=${display:-${my_display:-2560x1440}} scale=${scale:-${my_scale:-1}} rate=${rate:-${my_rate:-120}}
[[ $display =~ ^([0-9]+)x([0-9]+)$ ]] || { echo "a display is <width>x<height>, not $display" >&2; exit 2; }
width=${BASH_REMATCH[1]} height=${BASH_REMATCH[2]}
[[ $scale =~ ^[0-9]+(\.[0-9]+)?$ ]] || { echo "a scale is a number, not $scale" >&2; exit 2; }

[ -z "$out" ] || out=$(realpath -m "$out")
cd "$(dirname "$0")/.."
out=${out:-$PWD/perf-log/runs/$(date +%Y%m%d-%H%M%S)-$sandbox-$scenario}
export ETERNAL_API_TOKEN=${ETERNAL_API_TOKEN:-placeholder}
# A folder of its own, so that a `cargo run --release` that is open keeps its binary.
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target/perf}
cargo build --release --locked --features "$features"

root=$(mktemp -d "${TMPDIR:-/tmp}/quadrant-perf.XXXXXX"); trap 'rm -rf "$root"' EXIT
mkdir -p "$root"/{home,out} "$out"
cp --reflink=auto "$CARGO_TARGET_DIR/release/quadrant_next" "$root/quadrant_next"
large=(); [ "$sandbox" = small ] || large=(--large)
scripts/sandbox.sh "${large[@]}" "$root/home/box" /home/alex/box
app=(/mnt/quadrant_next --data-dir /home/alex/box/data --mc-folder /home/alex/box/mc
  --perf "$scenario" --perf-runs "$runs" --perf-rate "$rate" --perf-out /mnt/out)

box=(bwrap --dev-bind / / --tmpfs /home --bind "$root/home" /home/alex
  --tmpfs /tmp --tmpfs /run/user --perms 0700 --dir "/run/user/$UID" --tmpfs /mnt --bind "$root" /mnt
  --die-with-parent --unshare-pid --proc /proc --clearenv --setenv PATH "$PATH" --setenv HOME /home/alex
  --setenv USER alex --setenv LANG en_US.UTF-8 --setenv LC_ALL en_US.UTF-8 --setenv TZ UTC
  --setenv XDG_RUNTIME_DIR "/run/user/$UID" --setenv QUADRANT_NATIVE_NO_DIALOG 1 --chdir /mnt)
if [ -n "$visible" ]; then
  [ -n "${WAYLAND_DISPLAY:-}" ] || { echo "--visible needs a Wayland desktop" >&2; exit 1; }
  # Only the desktop's own socket is let in; a bus of its own keeps the app
  # away from a Quadrant that is running.
  socket=$WAYLAND_DISPLAY; [[ $socket = /* ]] || socket=$XDG_RUNTIME_DIR/$socket
  box+=(--ro-bind "$socket" "/run/user/$UID/wayland-0" --setenv WAYLAND_DISPLAY wayland-0)
  session=("${app[@]}" --perf-placement visible)
else
  # KWin's own --scale makes the display larger and leaves its scale at 1.
  mkdir -p "$root/home/.config"
  cat >"$root/home/.config/kwinoutputconfig.json" <<JSON
[{"name":"outputs","data":[{"connectorName":"Virtual-0","scale":$scale,
  "mode":{"basic":{"width":$width,"height":$height,"refreshRate":60000},"flags":1}}]},
{"name":"setups","data":[{"lidClosed":false,"outputs":[{"enabled":true,"outputIndex":0,
  "position":{"x":0,"y":0},"priority":0,"replicationSource":""}]}]}]
JSON
  session=(kwin_wayland --virtual --width "$width" --height "$height" --no-lockscreen
    --no-global-shortcuts --socket quadrant-perf-0 --exit-with-session "${app[*]}")
fi
# KWin doesn't pass on that the app failed, so its last file says how it went.
if ! "${box[@]}" dbus-run-session "${session[@]}" >"$root/log" 2>&1 || [ ! -e "$root/out/summary.txt" ]; then
  tail -40 "$root/log" >&2; echo "the perf run failed" >&2; exit 1
fi
grep -E '^  [a-z-]+ run [0-9]+:|panick' "$root/log" || true
cp -r "$root"/out/. "$out"
echo
echo "$sandbox sandbox, median of $runs runs ($out):"
cat "$out/summary.txt"
