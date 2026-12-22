#!/usr/bin/env bash
# Deletes the Tauri app and its React renderer from the working tree, once a
# stable release of the GPUI app has replaced them. native-validate.yml runs
# this before it builds, so nothing in src-gpui/ can come to depend on them.
#
# To do it for good, run it and take out what only they needed:
#   - quadrant-core's `ports::Shell`, which src-tauri alone implements, where
#     TESTING.md and docs/ list it too, and the `pub` of its
#     `config::get_config_dir`.
#   - What the root AGENTS.md, README, DEVELOP.md and TESTING.md say about
#     Tauri, React and bun; in docs/, the commands and events of
#     backend-compatibility.md and the Tauri host of quadrant-core-architecture.md;
#     their entries in .gitignore and .vscode/.
#   - The comments in src-gpui/ that explain Rust by naming a file of theirs:
#     git grep -nE '[A-Za-z]\.tsx?\b|tauri\.conf|src-tauri|design-sync|\.\./src' src-gpui
#   - scripts/extract-icons.mjs's use of the root's node_modules: it reads
#     react-icons from there, so it needs a copy of its own.
#   - This script, native-validate.yml's step that runs it, and what src-gpui's
#     README and AGENTS.md say about it and about the frozen app.
# The takeover scripts and native-takeover.yml stay for as long as installed
# Tauri apps still update to this one.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# public/'s logos and Screenshots/ stay: released versions, the API and the
# websites load them from the next branch.
rm -rf \
  src src-tauri scripts .design-sync \
  public/Inter-Font.ttf public/tray.png public/tray.svg \
  index.html package.json bun.lock tsconfig.json tsconfig.node.json \
  vite.config.ts vitest.config.ts eslint.config.js postcss.config.cjs \
  Quadrant.desktop LICENSE.rtf \
  .github/workflows/validate-desktop.yml
