#!/usr/bin/env bash
# Prints the rpm version of Cargo.toml's version. rpm versions can't contain
# '-': as in the Tauri app's rpm, the pre-release follows a '~', which sorts
# before the release itself, so 27.1.0-preview.8 is 27.1.0~preview.8.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$(dirname "$0")/../Cargo.toml" | head -n1)
echo "${version//-/\~}"
