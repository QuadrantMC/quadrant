#!/usr/bin/env bash
# Linux's sandbox.ps1: writes a throwaway Quadrant data folder and Minecraft
# folder, so the app can run without touching real data. Two modpacks and some
# installed packs; --large has what perf runs measure on: 300 more modpacks,
# 500 mods in the applied one, and about 1000 resource and shader packs across
# the Minecraft folder and three Prism Launcher instances. Always the same for
# the same version of Bash, but the names and counts aren't those of sandbox.ps1.
# Usage: scripts/sandbox.sh [--large] <new folder> [<where the app sees it>]
#   scripts/sandbox.sh /tmp/box && cargo run -- --data-dir /tmp/box/data --mc-folder /tmp/box/mc
set -euo pipefail
large=
if [ "${1:-}" = --large ]; then large=1; shift; fi
root=${1:?a folder to make}
if [ -e "$root" ] && [ -n "$(ls -A "$root")" ]; then echo "$root is not empty" >&2; exit 1; fi
mkdir -p "$root"
root=$(realpath "$root"); seen=${2:-$root}; mc=$root/mc
mkdir -p "$root/data" "$mc/modpacks"
RANDOM=42

slugs=(sodium lithium iris create jei waystones appleskin jade terralith farmers-delight
  modmenu cloth-config architectury balm ferrite-core entityculling continuity indium
  supplementaries moonlight geckolib curios botania mekanism ae2 storage-drawers
  quark zeta xaeros-minimap journeymap travelers-backpack sophisticated-backpacks)

# Sets `mods` to this many names, all different.
make_mods() { # count tag
  local i; mods=()
  for ((i = 1; i <= $1; i++)); do
    printf -v "mods[$i]" '%s-%s%03d' "${slugs[RANDOM % ${#slugs[@]}]}" "$2" "$i"
  done
}

# Each mod has a name, so that listing asks no provider for it, and a jar, so
# that the pack has no unknown files.
modpack() { # name version loader mods...
  local name=$1 version=$2 loader=$3 dir=$mc/modpacks/$1 entries="" mod; shift 3
  mkdir -p "$dir"
  for mod in "$@"; do
    printf fixture >"$dir/$mod.jar"
    entries+="${entries:+,}{\"name\":\"$mod\",\"id\":\"fixture-$mod\",\"downloadCount\":0,\"version\":\"1.0.0\",\"modType\":\"Mod\",\"source\":\"ModSource.modRinth\",\"slug\":\"$mod\",\"thumbnailUrls\":[],\"description\":\"\",\"license\":\"\",\"modIconUrl\":\"\",\"downloadUrl\":\"https://cdn.modrinth.com/data/fixture/$mod.jar\"}"
  done
  printf '{"modConfigVersion":"2","quadrantVersion":"fixture","name":"%s","version":"%s","modLoader":"%s","mods":[%s]}' \
    "$name" "$version" "$loader" "$entries" >"$dir/modConfigV2.json"
}

file() { # path size
  mkdir -p "$(dirname "$1")"; truncate -s "$2" "$1"; touch -d "2026-09-19 14:46" "$1"
}

pack_files() { # folder prefix count
  local i name; mkdir -p "$1"
  for ((i = 1; i <= $3; i++)); do
    printf -v name '%s/%s_%04d_v1.%d.zip' "$1" "$2" "$i" $((RANDOM % 20))
    truncate -s $((1024 + RANDOM * 2 % 64512)) "$name"
  done
  touch -d "2026-09-19 14:46" "$1"/*
}

instance() { # name components
  local dir=$root/prism/instances/$1; mkdir -p "$dir/minecraft"
  printf '[General]\nname=%s\n' "$1" >"$dir/instance.cfg"
  printf '{"formatVersion":1,"components":[%s]}' "$2" >"$dir/mmc-pack.json"
}

minecraft='{"uid":"net.minecraft","version":"1.21.1"}'
mods=(sodium lithium iris)
[ -z "$large" ] || make_mods 500 a
modpack "Alpha Pack" 1.21.1 Fabric "${mods[@]}"
modpack "Beta Pack" 1.20.1 Forge jei
# As Quadrant applies a modpack: `mods` links to its folder.
ln -s "$seen/mc/modpacks/Alpha Pack" "$mc/mods"
file "$mc/resourcepacks/FA+All_Extensions-v1.9.2.zip" 380621
file "$mc/resourcepacks/FreshAnimations_v1.10.5.zip" 645632
file "$mc/shaderpacks/Bliss_v2.1.2.zip" 1782579
file "$mc/shaderpacks/ComplementaryReimagined_r5.5.zip" 912000
instance Survival "$minecraft"
file "$root/prism/instances/Survival/minecraft/resourcepacks/FreshAnimations_v1.10.5.zip" 645632

if [ -z "$large" ]; then
  # The modpack is applied to this one too.
  instance Modded "$minecraft"',{"uid":"net.fabricmc.fabric-loader","version":"0.16.5"}'
  ln -s "$seen/mc/modpacks/Alpha Pack" "$root/prism/instances/Modded/minecraft/mods"
else
  loaders=(Fabric Forge NeoForge Quilt)
  versions=(1.21.1 1.20.1 1.20.4 1.19.2 1.18.2)
  for ((pack = 1; pack <= 300; pack++)); do
    loader=${loaders[RANDOM % 4]} version=${versions[RANDOM % 5]}
    make_mods $((10 + RANDOM % 140)) "p$pack-"
    printf -v name 'Library Pack %03d' "$pack"
    modpack "$name" "$version" "$loader" "${mods[@]}"
  done
  pack_files "$mc/resourcepacks" Resources 400
  pack_files "$mc/shaderpacks" Shaders 150
  for name in Survival Creative Skyblock; do
    [ "$name" = Survival ] || instance "$name" "$minecraft"
    pack_files "$root/prism/instances/$name/minecraft/resourcepacks" "$name-Resources" 120
    pack_files "$root/prism/instances/$name/minecraft/shaderpacks" "$name-Shaders" 30
  done
fi
# On by default, Prism Launcher support would find a real one.
printf '{"prismLauncherFolder":"%s"}' "$seen/prism" >"$root/data/config.json"
echo "$root ($(find "$root" -type f | wc -l) files)"
