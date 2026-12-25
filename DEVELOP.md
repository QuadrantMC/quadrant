<!-- @format -->

Quadrant is the Rust app in [`src-gpui`](src-gpui/README.md). To develop it, install [Rust](https://rustup.rs) and, on Linux, the libraries its README lists under "Packaging". Then, in `src-gpui`:

- `cargo run --no-default-features -- --data-dir <folder> --mc-folder <folder>` runs it on folders of your own. Without the two flags it uses your real Quadrant data and Minecraft folder.
- CurseForge support, on by default, needs `ETERNAL_API_TOKEN` set when you build.
- `cargo test --workspace --no-default-features` runs the tests. See [TESTING.md](TESTING.md).
- `bash scripts/package.sh` builds the release packages for your system.
