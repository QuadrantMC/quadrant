# Testing

Quadrant's app and its crates have Rust unit tests and
integration tests (HTTP + filesystem). CI runs them on Linux, Windows and macOS
via `.github/workflows/validate.yml`.

## Running the tests

### Rust

The `curseforge` feature, on by default, reads
`ETERNAL_API_TOKEN` at compile time; any value works:

```sh
ETERNAL_API_TOKEN=dev cargo test --workspace
```

`quadrant-core` alone compiles and tests **credential-free**, without the
CurseForge provider's tests unless you add `--features curseforge`.

Use the default (dev) profile; release builds are far too slow for tests. Also run `cargo fmt --all --check` before pushing.

## How the layers are built

### Rust — dependency injection via ports

`quadrant-core` takes its host services as `&impl Trait` parameters
(`SettingsStore`, `SecretStore`, `EventSink` in
`crates/quadrant-core/src/ports.rs`). Tests supply small hand-rolled fakes —
there is **no mocking framework** and we don't add one. The settings store and event
sink most tests pass in are in `test_support.rs`. The account tests share their secret
store, and the server they talk to, in `account/client.rs` (`testing`).

- **Pure logic** (model conversions, serde round-trips, fingerprinting, name/path
  validation, RSS parsing): tested directly with fixed inputs.
- **Filesystem** (`modpacks/`, `cache.rs`): tested with `tempfile::tempdir()`.
  Functions take `mc_folder: &Path`, so tests point them at a temp dir. `cache.rs`
  reads a global cache dir; a test-only `QUADRANT_TEST_CACHE_DIR` override
  seam redirects it (guarded by a test mutex).
- **HTTP** (`providers/*`, `account/*`): tested with `httpmock`. Provider tests start a
  `test_support::ProviderServer`: it sends both providers' requests to one mock server
  through a test-only env seam (`QUADRANT_TEST_MODRINTH_API_BASE`,
  `QUADRANT_TEST_CURSEFORGE_API_BASE`), empties the process-wide HTTP cache and keeps
  other provider tests waiting. The account backend honors `QUADRANT_API_BASE_URL` at
  runtime, and its tests must lock `test_support::ACCOUNT_ENV_TEST_MUTEX`. Xbox Live and
  Minecraft's services move with the test-only `QUADRANT_TEST_MINECRAFT_API_BASE`; the host's
  `FakeMinecraft` (feature `launcher`) stands in for them and for the API's Minecraft routes.
  A test's host shows the launcher; `Folders::host_with(&[])` starts one as a release does.

`quadrant-host` tests (`crates/quadrant-host/src`) sit in the module that owns
the state they are about, such as `config_store.rs` or `notifications.rs`. `testing.rs`
has what they share: `Folders` is a Minecraft folder with one modpack beside a Prism
Launcher, with the keyring in memory, and `Fixture` adds a signed-in host. It starts one
`httpmock` server as the Quadrant API and Modrinth and seeds the mod cache, so an
install runs whole without a network. quadrant-core's `test-support` feature, which only
the host's dev-dependencies enable, gives it core's own provider and cache seams.

## Adding tests

- Match the existing idiom of the file/area you're touching.
- Prefer testing **behavior** (observable output) over implementation details.
- When you add product logic, add coverage for it. A green build is not verification.
- If a Rust function is hard to test because it does its own I/O or reads a global,
  add a narrow injection seam (a `&Path`/base-URL parameter, or a `#[cfg(test)]`
  env override) rather than reaching for a mocking framework.
