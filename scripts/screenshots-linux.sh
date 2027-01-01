#!/usr/bin/env bash
# Takes every --screenshot picture on Linux, in a KWin session of its own
# over made-up folders (what scripts/sandbox.ps1 writes), so nothing of the
# user's is read, changed or shown. Needs bubblewrap, KWin and Spectacle.
# Usage: scripts/screenshots-linux.sh <output folder>
# QUADRANT_NATIVE_SCREENSHOT_ONLY=<scene> takes only that scene's pictures.
# QUADRANT_NATIVE_SCREENSHOT_FEATURES=updater builds with more features.
# QUADRANT_FEATURES=launcher shows the launcher, which a release hides at first.
set -euo pipefail
mkdir -p "$1"
out=$(realpath "$1")
cd "$(dirname "$0")/.."
export QUADRANT_API_KEY=dev QUADRANT_OAUTH2_CLIENT_ID=dev QUADRANT_OAUTH2_CLIENT_SECRET=dev
export ETERNAL_API_TOKEN=${ETERNAL_API_TOKEN:-placeholder}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target}
cargo build --features "screenshot${QUADRANT_NATIVE_SCREENSHOT_FEATURES:+,$QUADRANT_NATIVE_SCREENSHOT_FEATURES}"
root=$(mktemp -d "${TMPDIR:-/tmp}/quadrant-shots.XXXXXX"); trap 'rm -rf "$root"' EXIT
mkdir -p "$root"/{home,out}
cp --reflink=auto "$CARGO_TARGET_DIR/debug/quadrant_next" "$root/quadrant_next"
box="$root/home/box"; mc="$box/mc"
mkdir -p "$mc"/{modpacks,resourcepacks,shaderpacks} "$box/data" "$box/prism/instances"
pack() { # name version loader mods...
  local name=$1 version=$2 loader=$3 dir="$mc/modpacks/$1" mods="" m; shift 3; mkdir -p "$dir"
  for m in "$@"; do printf fixture >"$dir/$m.jar"
    mods+="${mods:+,}{\"name\":\"$m\",\"id\":\"fixture-$m\",\"downloadCount\":0,\"version\":\"1.0.0\",\"modType\":\"Mod\",\"source\":\"ModSource.modRinth\",\"slug\":\"$m\",\"thumbnailUrls\":[],\"description\":\"\",\"license\":\"\",\"modIconUrl\":\"\",\"downloadUrl\":\"https://cdn.modrinth.com/data/fixture/$m.jar\"}"; done
  printf '{"modConfigVersion":"2","quadrantVersion":"fixture","name":"%s","version":"%s","modLoader":"%s","mods":[%s]}' "$name" "$version" "$loader" "$mods" >"$dir/modConfigV2.json"
}
pack "Alpha Pack" 1.21.1 Fabric sodium lithium iris
pack "Beta Pack" 1.20.1 Forge jei
ln -s "/home/alex/box/mc/modpacks/Alpha Pack" "$mc/mods"
file() { mkdir -p "$(dirname "$1")"; truncate -s "$2" "$1"; touch -d "2026-09-19 14:46" "$1"; }
file "$mc/resourcepacks/FA+All_Extensions-v1.9.2.zip" 380621
file "$mc/resourcepacks/FreshAnimations_v1.10.5.zip" 645632
file "$mc/shaderpacks/Bliss_v2.1.2.zip" 1782579
file "$mc/shaderpacks/ComplementaryReimagined_r5.5.zip" 912000
instance() { mkdir -p "$box/prism/instances/$1/minecraft"; printf '[General]\nname=%s\n' "$1" >"$box/prism/instances/$1/instance.cfg"
  printf '{"formatVersion":1,"components":[%s]}' "$2" >"$box/prism/instances/$1/mmc-pack.json"; }
instance Survival '{"uid":"net.minecraft","version":"1.21.1"}'
file "$box/prism/instances/Survival/minecraft/resourcepacks/FreshAnimations_v1.10.5.zip" 645632
instance Modded '{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.5"}'
ln -s "/home/alex/box/mc/modpacks/Alpha Pack" "$box/prism/instances/Modded/minecraft/mods"
profile() { printf '"%s":{"name":"%s","type":"custom","lastVersionId":"%s","lastUsed":"%sT10:00:00.000Z"}' "$1" "$1" "$2" "$3"; }
printf '{"profiles":{%s,%s}}' "$(profile "Friends' server" 1.21.1 2026-09-19)" "$(profile Snapshots 1.20.1 2026-08-02)" >"$mc/launcher_profiles.json"
printf '{"prismLauncherFolder":"/home/alex/box/prism"}' >"$box/data/config.json"
cat >"$root/bus.conf" <<'XML'
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
XML
sources="${CARGO_HOME:-$HOME/.cargo}/registry/src"
session='timeout 1800 kwin_wayland --virtual --width 2560 --height 1600 --no-lockscreen --no-global-shortcuts \
  --socket quadrant-shots-0 --exit-with-session \
  "/mnt/quadrant_next --data-dir /home/alex/box/data --mc-folder /home/alex/box/mc --screenshot /mnt/out"'
bwrap --dev-bind / / --tmpfs /home --bind "$root/home" /home/alex --ro-bind "$sources" "$sources" \
  --tmpfs /tmp --tmpfs /run/user --perms 0700 --dir /run/user/$UID --tmpfs /mnt --bind "$root" /mnt \
  --die-with-parent --unshare-pid --proc /proc --clearenv --setenv PATH "$PATH" --setenv HOME /home/alex \
  --setenv USER alex --setenv LANG en_US.UTF-8 --setenv LC_ALL en_US.UTF-8 --setenv TZ UTC \
  --setenv XDG_RUNTIME_DIR "/run/user/$UID" --setenv KWIN_SCREENSHOT_NO_PERMISSION_CHECKS 1 --setenv QUADRANT_NATIVE_SCREENSHOT_ALL 1 --chdir /mnt \
  ${QUADRANT_NATIVE_SCREENSHOT_ONLY:+--setenv QUADRANT_NATIVE_SCREENSHOT_ONLY "$QUADRANT_NATIVE_SCREENSHOT_ONLY"} \
  ${QUADRANT_FEATURES:+--setenv QUADRANT_FEATURES "$QUADRANT_FEATURES"} \
  dbus-run-session --config-file=/mnt/bus.conf bash -c "$session" >"$root/log" 2>&1 || { tail -40 "$root/log"; cp -r "$root"/out/. "$out"; exit 1; }
grep -iE "panick|error|failed" "$root/log" | head -20 || true
cp -r "$root"/out/. "$out"; find "$out" -name '*.png' | wc -l
