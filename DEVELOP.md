<!-- @format -->

Quadrant is the Rust app in [`src-gpui`](src-gpui/README.md). To develop it, install [Rust](https://rustup.rs) and, on Linux, the libraries its README lists under "Packaging". Then, in `src-gpui`:

- `cargo run --no-default-features -- --data-dir <folder> --mc-folder <folder>` runs it on folders of your own. Without the two flags it uses your real Quadrant data and Minecraft folder.
- CurseForge support, on by default, needs `ETERNAL_API_TOKEN` set when you build.
- `cargo test --workspace --no-default-features` runs the tests. See [TESTING.md](TESTING.md).
- `bash scripts/package.sh` builds the release packages for your system.

## The retired Tauri app

`src` and `src-tauri` hold the app Quadrant was before. It is frozen until it's deleted: it takes only what keeps it compiling after a change to the shared crates in `src-gpui/crates`. To run it, install [Tauri's prerequisites](https://tauri.app/start/prerequisites/), on Linux `libsecret-1-dev` too, and bun, then run `bun install` and `bun tauri dev -- -- --no-default-features` at the repository's root.
