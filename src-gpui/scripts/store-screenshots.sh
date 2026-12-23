#!/usr/bin/env bash
# Takes the pictures in ../Screenshots again: the README, the store listings
# and the website show them. The app runs on a made-up library, inside a KWin
# session of its own that sees neither the real home folder nor the real
# session, so nothing of the user's is read or changed and nothing shows on
# the screen.
#   scripts/store-screenshots.sh [output folder]
# Needs bubblewrap, KWin, Spectacle, and ETERNAL_API_TOKEN for the CurseForge
# results.
set -euo pipefail

cd "$(dirname "$0")/.."
out=${1:-../Screenshots}
: "${ETERNAL_API_TOKEN:?is needed for the CurseForge results}"

export QUADRANT_API_KEY=dev QUADRANT_OAUTH2_CLIENT_ID=dev QUADRANT_OAUTH2_CLIENT_SECRET=dev
cargo build --features screenshot

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root"/{home,out}
cp --reflink=auto "${CARGO_TARGET_DIR:-target}/debug/quadrant_next" "$root/quadrant_next"
mc="$root/home/.minecraft"
mkdir -p "$mc"/{modpacks,resourcepacks,shaderpacks} "$root/home/data" "$root/home/prism/instances"

# pack <name> <Minecraft version> <loader> <number of mods>. Every mod has a
# name and a file, so the app neither looks it up nor reports unknown files.
pack() {
  local dir="$mc/modpacks/$1" mods="" i
  mkdir -p "$dir"
  for ((i = 1; i <= $4; i++)); do
    : >"$dir/mod-$i.jar"
    mods+="${mods:+,}{\"name\":\"Mod $i\",\"id\":\"mod-$i\",\"downloadCount\":0,\"version\":\"1.0.0\",\"modType\":\"Mod\",\"source\":\"ModSource.modRinth\",\"slug\":\"mod-$i\",\"thumbnailUrls\":[],\"description\":\"\",\"license\":\"\",\"modIconUrl\":\"\",\"downloadUrl\":\"https://cdn.modrinth.com/data/fixture/mod-$i.jar\"}"
  done
  printf '{"modConfigVersion":"2","quadrantVersion":"fixture","name":"%s","version":"%s","modLoader":"%s","mods":[%s]}' \
    "$1" "$2" "$3" "$mods" >"$dir/modConfigV2.json"
}
# synced <name> <id> <time>, matching store_synced() in src/harness/screenshot/samples.rs.
synced() {
  printf '{"last_synced":%s,"modpack_id":"%s"}' "$3" "$2" >"$mc/modpacks/$1/quadrantSync.json"
}
pack "Optimized 26.4" 26.4 Fabric 35
pack "Create and Friends" 1.21.1 Fabric 84
pack "Vanilla Plus" 1.21.11 NeoForge 22
synced "Optimized 26.4" cloud-alpha 1797867840
synced "Create and Friends" cloud-gamma 1797612900
ln -s "/home/alex/.minecraft/modpacks/Optimized 26.4" "$mc/mods"

# file <path> <size in KiB> <date>
file() { truncate -s "$2K" "$mc/$1" && touch -d "$3" "$mc/$1"; }
file resourcepacks/FreshAnimations_v1.10.5.zip 631 "2026-12-05 18:20"
file resourcepacks/FA+All_Extensions-v1.9.2.zip 372 "2026-12-05 18:21"
file shaderpacks/ComplementaryReimagined_r5.8.zip 912 "2026-12-12 20:04"
file shaderpacks/BSL_v10.1.zip 1204 "2026-12-12 20:05"
file shaderpacks/Bliss_v2.1.2.zip 1741 "2026-12-12 20:07"
printf '{"prismLauncherFolder":"/home/alex/prism"}' >"$root/home/data/config.json"

# KWin takes --scale only for windows on another desktop, so the virtual
# screen's scale comes from its settings.
mkdir "$root/home/.config"
printf '[{"name":"outputs","data":[{"connectorName":"Virtual-0","scale":1.75}]},{"name":"setups","data":[{"lidClosed":false,"outputs":[{"enabled":true,"outputIndex":0,"position":{"x":0,"y":0},"priority":0,"replicationSource":""}]}]}]' \
  >"$root/home/.config/kwinoutputconfig.json"

# A bus that starts no services: no portal, no keyring.
cat >"$root/bus.conf" <<'XML'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML

# A debug build reads the icons of its dependencies from their sources.
sources="${CARGO_HOME:-$HOME/.cargo}/registry/src"

# The app looks for the socket's name to know that it runs in here.
session='kwin_wayland --virtual --width 2560 --height 1600 \
  --no-lockscreen --no-global-shortcuts --socket quadrant-shots-0 --exit-with-session \
  "/shots/quadrant_next --data-dir /home/alex/data --mc-folder /home/alex/.minecraft --screenshot /shots/out"'
bwrap --dev-bind / / --tmpfs /home --bind "$root/home" /home/alex --ro-bind "$sources" "$sources" \
  --tmpfs /tmp --tmpfs /run/user --perms 0700 --dir /run/user/$UID \
  --tmpfs /mnt --bind "$root" /mnt --die-with-parent --unshare-pid --proc /proc \
  --clearenv --setenv PATH "$PATH" --setenv HOME /home/alex --setenv USER alex \
  --setenv LANG en_US.UTF-8 --setenv LC_ALL en_US.UTF-8 --setenv TZ UTC \
  --setenv XDG_RUNTIME_DIR "/run/user/$UID" --setenv KWIN_SCREENSHOT_NO_PERMISSION_CHECKS 1 \
  --chdir /mnt \
  dbus-run-session --config-file=/mnt/bus.conf bash -c "${session//\/shots//mnt}"

mkdir -p "$out"
cp "$root"/out/{1,2,3,4}.png "$out"
