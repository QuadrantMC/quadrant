#!/usr/bin/env bash
# Builds the packages a release ships for the system it runs on, into dist/,
# under the names the stores' workflows expect:
#   Linux    Quadrant_<version>_<amd64|arm64>.deb
#            Quadrant_<version>_<x86_64|aarch64>.AppImage
#            Quadrant-<version>-1.<x86_64|aarch64>.rpm
#   Windows  Quadrant_<version>_<x64|arm64>-setup.exe
#   macOS    Quadrant_<version>_aarch64.dmg
#            Quadrant_<version>_aarch64.app.tar.gz, which the updater installs
# release.yml signs and uploads them, and takeover.yml installs them
# over the Tauri app's.
#
# The credentials the environment holds are compiled in; without
# ETERNAL_API_TOKEN CurseForge is left out. It installs the packagers it needs
# with `cargo install`. Linux packages need at least the glibc they were built
# with.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

triple="$(rustc -vV | sed -n 's/^host: //p')"
arch="${triple%%-*}"
version="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n1)"

# The packagers look in target/.
unset CARGO_TARGET_DIR
export CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 CARGO_PROFILE_RELEASE_STRIP=symbols
set --
[ -n "${ETERNAL_API_TOKEN:-}" ] || set -- --no-default-features --features launcher
cargo build --release --locked --features updater "$@"
bash scripts/stage-sidecars.sh "$@"
# Nothing below needs them: they are in the binaries now.
unset QUADRANT_API_KEY QUADRANT_OAUTH2_CLIENT_ID QUADRANT_OAUTH2_CLIENT_SECRET ETERNAL_API_TOKEN

# From crates.io rather than a GitHub release download, which 504s now and
# then. cargo leaves a version it finds installed alone.
bash scripts/retry.sh cargo install --locked cargo-packager@0.11.8
packager() { bash scripts/retry.sh cargo packager --release -f "$1"; }

rm -rf dist
mkdir dist
# cargo-packager names its files after the binary.
collect() {
  for file in "$@"; do cp "$file" "dist/Quadrant_${file#target/release/quadrant_next_}"; done
}

case "$triple" in
  *linux*)
    # cargo-packager writes AppRun as 0764 and copies it into the AppDir, which
    # appimagetool now refuses unless everyone can run it, so put it there as
    # 0755 first; the packager leaves a tool it finds alone.
    tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
    apprun="$tools/AppRun-$arch"
    mkdir -p "$tools"
    if [ ! -s "$apprun" ]; then
      url="https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$arch"
      curl --proto '=https' --tlsv1.2 --retry 5 --retry-all-errors --location --fail --silent --show-error -o "$apprun.part" "$url"
      mv "$apprun.part" "$apprun"
    fi
    chmod 0755 "$apprun"
    # For linuxdeploy: its plugins are AppImages, and CI runners have no FUSE.
    # Its strip can't read a newer distribution's libraries, which come
    # stripped, as the build does. VERSION goes into the AppImage's desktop file.
    APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1 VERSION="$version" packager deb,appimage
    # cargo-packager only writes gzip; xz takes a third off the download.
    for deb in target/release/quadrant_next_"$version"_*.deb; do
      rm -rf target/deb
      dpkg-deb -R "$deb" target/deb
      dpkg-deb --root-owner-group -Zxz -b target/deb "$deb"
    done
    collect target/release/quadrant_next_"$version"_*.deb target/release/quadrant_next_"$version"_*.AppImage

    # rpm versions can't contain '-': as in the Tauri app's rpm, the
    # pre-release follows a '~', which sorts before the release itself.
    rpm_version="${version//-/\~}"
    bash scripts/retry.sh cargo install --locked cargo-generate-rpm@0.21.1
    cargo generate-rpm -s "version = \"$rpm_version\"" -s 'release = "1"'
    cp "target/generate-rpm/quadrant-$rpm_version-1.$arch.rpm" "dist/Quadrant-$version-1.$arch.rpm"
    ;;
  *windows*)
    # Scoop's NSIS sets NSISDIR, which hides cargo-packager's NSIS plugins.
    unset NSISDIR
    packager nsis
    collect target/release/quadrant_next_"$version"_*-setup.exe
    ;;
  *darwin*)
    packager app
    # Ad-hoc signed: no Developer ID yet.
    codesign --force --deep --sign - target/release/Quadrant.app
    tar -czf "dist/Quadrant_${version}_$arch.app.tar.gz" -C target/release Quadrant.app
    rm -rf target/dmg
    mkdir target/dmg
    cp -R target/release/Quadrant.app target/dmg/
    ln -s /Applications target/dmg/Applications
    # With a size of our own: hdiutil's guess can be too small for the app,
    # which then fails with "No space left on device".
    size=$(($(du -sm target/dmg | cut -f1) + 64))
    hdiutil create -volname Quadrant -srcfolder target/dmg -size "${size}m" -ov -format UDZO "dist/Quadrant_${version}_$arch.dmg"
    ;;
esac
ls -l dist
