#!/usr/bin/env bash
# Checks that Quadrant.app takes over the Tauri app's bundle the way the Tauri
# updater installs it: the .app.tar.gz's contents, without their top folder,
# replace the installed bundle. Works in a temporary folder, never in
# /Applications, and runs the app against an empty data folder.
#
#   takeover-macos.sh <Quadrant_..._aarch64.app.tar.gz>
#
# TAURI_VERSION picks the Tauri release to update from.
set -euo pipefail

tauri_version="${TAURI_VERSION:-27.1.0-preview.7}"
update="$1"
work="$(mktemp -d)"
trap 'pkill -f "$work/Quadrant.app" || true; rm -rf "$work"' EXIT
app="$work/Quadrant.app"
plist() { /usr/libexec/PlistBuddy -c "Print $1" "$app/Contents/Info.plist"; }
check() { if [ "$2" != "$3" ]; then echo "FAILED: $1: '$2' became '$3'" >&2; exit 1; fi; echo "ok: $1 is $3"; }

curl --proto '=https' --retry 5 --fail --location --silent --show-error -o "$work/tauri.tar.gz" \
  "https://github.com/QuadrantMC/quadrant/releases/download/v$tauri_version/Quadrant_aarch64.app.tar.gz"
tar -xzf "$work/tauri.tar.gz" -C "$work"
[ -d "$app" ] || { echo "the Tauri update holds no Quadrant.app" >&2; exit 1; }
identifier="$(plist CFBundleIdentifier)"
name="$(plist CFBundleName)"

mkdir "$work/extracted"
tar -xzf "$update" -C "$work/extracted" --strip-components 1
mv "$app" "$work/Quadrant.old"
mv "$work/extracted" "$app"

check "the bundle identifier" "$identifier" "$(plist CFBundleIdentifier)"
check "the bundle name" "$name" "$(plist CFBundleName)"
types="$(plist CFBundleURLTypes)"
for scheme in quadrantnext curseforge modrinth; do
  grep -qw "$scheme" <<<"$types" || { echo "FAILED: $scheme links aren't registered" >&2; exit 1; }
done
echo "ok: the link schemes are registered"
codesign --verify --deep --strict "$app"
echo "ok: the signature holds"
"$app/Contents/MacOS/quadrantmc" --version

mkdir "$work/data" "$work/mc"
open -n "$app" --stdout "$work/out.log" --stderr "$work/app.log" --args --debug --noupdater --data-dir "$work/data" --mc-folder "$work/mc"
sleep 20
if ! pgrep -f "$app/Contents/MacOS/$(plist CFBundleExecutable)" >/dev/null || [ -e "$work/data/crash.log" ]; then
  echo "FAILED: the app isn't running" >&2
  cat "$work/app.log" "$work/data/crash.log" >&2 || true
  exit 1
fi
echo "ok: the app runs"
