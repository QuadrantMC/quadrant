#!/usr/bin/env bash
# Deletes the Tauri app and its React renderer from the working tree, once a
# stable release of the GPUI app has replaced them. native-validate.yml runs
# this before it builds, so nothing in src-gpui/ can come to depend on them.
#
# To do it for good: run it, commit, and drop what the root AGENTS.md, README,
# DEVELOP.md and TESTING.md say about Tauri, React and bun.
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
