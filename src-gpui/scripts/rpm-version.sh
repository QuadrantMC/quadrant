#!/usr/bin/env bash
# Prints the rpm version of Cargo.toml's version. rpm versions can't contain
# '-': as in the Tauri app's rpm, the pre-release follows a '~', which sorts
# before the release itself. `rpm -U` only goes up, so a `gpui-*` channel is
# named `quadrant.gpui.*` there to sort above the Tauri app's `preview`, whose
# package it installs over, and below `stable`.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$(dirname "$0")/../Cargo.toml" | head -n1)
version="${version/-gpui-/-quadrant.gpui.}"
echo "${version//-/\~}"
