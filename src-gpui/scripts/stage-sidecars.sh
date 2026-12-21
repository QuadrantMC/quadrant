#!/usr/bin/env bash
# Builds the quadrantmc CLI from ../src-tauri and stages what the packages
# carry beside quadrant_next, as the Tauri app's bundles do:
#   target/sidecars/quadrantmc-<triple>[.exe]  cargo-packager's external-binaries
#   target/release/quadrantmc                  the rpm's asset (Linux)
#   target/release/user-path.ps1               the NSIS setup's PATH helper (Windows)
# Run from src-gpui/ after `cargo build --release`. Extra arguments go to the
# CLI's cargo build, e.g. --no-default-features without ETERNAL_API_TOKEN.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tauri="$here/../src-tauri"
triple="$(rustc -vV | sed -n 's/^host: //p')"
exe=""
case "$triple" in *windows*) exe=".exe" ;; esac

cargo build --release --locked --manifest-path "$tauri/Cargo.toml" -p quadrant-cli "$@"
built="${CARGO_TARGET_DIR:-$tauri/target}/release/quadrantmc$exe"

mkdir -p "$here/target/sidecars" "$here/target/release"
cp "$built" "$here/target/sidecars/quadrantmc-$triple$exe"
case "$triple" in
  *windows*) cp "$tauri/windows/user-path.ps1" "$here/target/release/user-path.ps1" ;;
  *linux*) cp "$built" "$here/target/release/quadrantmc" ;;
esac
echo "Staged quadrantmc for $triple"
