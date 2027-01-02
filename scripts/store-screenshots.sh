#!/usr/bin/env bash
# Takes the pictures in Screenshots again: the README, the store listings
# and the website show them. The app runs on a made-up library, inside a KWin
# session of its own that sees neither the real home folder nor the real
# session, so nothing of the user's is read or changed and nothing shows on
# the screen.
#   scripts/store-screenshots.sh [output folder]
# Needs bubblewrap, KWin, Spectacle, and ETERNAL_API_TOKEN for the CurseForge
# results.
set -euo pipefail

cd "$(dirname "$0")/.."
out=${1:-Screenshots}
: "${ETERNAL_API_TOKEN:?is needed for the CurseForge results}"

export QUADRANT_API_KEY=dev QUADRANT_OAUTH2_CLIENT_ID=dev QUADRANT_OAUTH2_CLIENT_SECRET=dev
cargo build --features screenshot

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root"/{home,out}
cp --reflink=auto "${CARGO_TARGET_DIR:-target}/debug/quadrant_next" "$root/quadrant_next"
mc="$root/home/.minecraft"
mkdir -p "$mc"/{modpacks,resourcepacks,shaderpacks} "$root/home/data" "$root/home/prism/instances"

# The modpacks of scripts/store-library, each mod with an empty file, so the app
# neither looks it up nor reports unknown files.
python3 - "$mc/modpacks" <<'PY'
import json, pathlib, sys, urllib.parse
for manifest in sorted(pathlib.Path("scripts/store-library").glob("*.json")):
    pack = pathlib.Path(sys.argv[1], manifest.stem)
    pack.mkdir()
    (pack / "modConfigV2.json").write_bytes(manifest.read_bytes())
    for mod in json.loads(manifest.read_text(encoding="utf-8"))["mods"]:
        (pack / urllib.parse.unquote(mod["downloadUrl"].rpartition("/")[2])).touch()
PY
# synced <name> <id> <time>, matching store_synced() in src/harness/screenshot/samples.rs.
synced() {
  printf '{"last_synced":%s,"modpack_id":"%s"}' "$3" "$2" >"$mc/modpacks/$1/quadrantSync.json"
}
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
  --setenv QUADRANT_FEATURES launcher,social,p2p --chdir /mnt \
  dbus-run-session --config-file=/mnt/bus.conf bash -c "${session//\/shots//mnt}"

mkdir -p "$out"
cp "$root"/out/{1,2,3,4,5,6}.png "$out"
