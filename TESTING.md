# Testing

Quadrant's app and shared crates in `src-gpui/` have Rust unit tests and
integration tests (HTTP + filesystem). CI runs them on Linux, Windows and macOS
via `.github/workflows/native-validate.yml`.

The retired Tauri app (`src-tauri/`) and its React renderer (`src/`) are frozen
and keep the tests they have. `.github/workflows/validate-desktop.yml` runs
those on Linux: `test-rust` when the shared crates or `src-tauri/` change,
`test-frontend` when the renderer does.

## Running the tests

### Rust

From `src-gpui/`. The `curseforge` feature, on by default, reads
`ETERNAL_API_TOKEN` at compile time; any value works:

```sh
ETERNAL_API_TOKEN=dev cargo test --workspace
```

`quadrant-core` alone compiles and tests **credential-free**, without the
CurseForge provider's tests unless you add `--features curseforge`.

The Tauri shell needs a value for every credential. Run it from `src-gpui/` too,
so that it builds with the toolchain pinned there:

```sh
QUADRANT_API_KEY=dev QUADRANT_OAUTH2_CLIENT_ID=dev \
QUADRANT_OAUTH2_CLIENT_SECRET=dev ETERNAL_API_TOKEN=dev \
cargo test --workspace --features updater --manifest-path ../src-tauri/Cargo.toml
```

Use the default (dev) profile; release builds are far too slow for tests. Also run `cargo fmt --all --check` before pushing.

### The Tauri app's renderer

From the repo root:

```sh
bun run test        # vitest run (one-shot, used in CI)
bun run test:watch  # vitest (watch mode)
```

Runner: **Vitest** with `@vitejs/plugin-react` (React Compiler preset) + jsdom, so
components compile and render exactly as in the app. Config: `vitest.config.ts`;
setup: `src/test/setup.ts` (jest-dom matchers). Test files are colocated with the
code as `*.test.ts` / `*.test.tsx`.

## How the layers are built

### Rust — dependency injection via ports

`quadrant-core` takes its host services as `&impl Trait` parameters
(`SettingsStore`, `SecretStore`, `EventSink`, `Shell` in
`src-gpui/crates/quadrant-core/src/ports.rs`). Tests supply small hand-rolled fakes —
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
  runtime, and its tests must lock `test_support::ACCOUNT_ENV_TEST_MUTEX`.

`quadrant-host` tests (`src-gpui/crates/quadrant-host/src`) sit in the module that owns
the state they are about, such as `config_store.rs` or `notifications.rs`. `testing.rs`
has what they share: `Folders` is a Minecraft folder with one modpack beside a Prism
Launcher, with the keyring in memory, and `Fixture` adds a signed-in host. It starts one
`httpmock` server as the Quadrant API and Modrinth and seeds the mod cache, so an
install runs whole without a network. quadrant-core's `test-support` feature, which only
the host's dev-dependencies enable, gives it core's own provider and cache seams.

The thin Tauri command layer (`src-tauri/src`) is deliberately not unit-tested — its
commands are one-line delegations to `QuadrantHost` or `quadrant-core`. Only what it
translates for the renderer has tests: the search page's words, which it turns into a
`SearchQuery`, and the names and payloads of its events (`src-tauri/src/events.rs`).

### The Tauri app's renderer — mock the Tauri boundary at the facade

All Tauri access funnels through `src/desktop/index.ts` (with a real `browserRuntime`
fake in `src/desktop/browser.ts`). Feature code never imports `@tauri-apps/*`
directly, so tests mock **the facade**, not the plugins:

```ts
vi.mock("./desktop", () => ({ invoke: ..., listen: ..., createDesktopStore: ... }));
vi.mock("../../../tools", () => ({ getModpacks: ..., /* ... */ }));
```

Stub every named export the component imports, or the module mock breaks the import.
Heavy child components (e.g. `ModpackView`, `Mod`) are stubbed to simple markers.
`src/desktop/runtime.ts` exports `__setRuntimeForTests(adapter | undefined)` to
inject a fake adapter or reset the memoized singleton between tests.

- **Pure logic** — `modLoaders.ts`, `uiScale.ts`, extracted `deepLinks.ts`,
  `snackbar.ts`, and `SearchPage/searchLogic.ts` are tested with no mocking.
- **`tools.ts`** — tested with the `./desktop` facade mocked.
- **Components** — tested with React Testing Library + `user-event`; async data
  loads are awaited with `waitFor`.
- **i18n** — `src/locales/locales.test.ts` asserts key parity across `en`/`tr`/`uk`
  and no empty values, guarding against silent drift (`fallbackLng` masks missing
  keys at runtime).

## Adding tests

- Match the existing idiom of the file/area you're touching.
- Prefer testing **behavior** (observable output) over implementation details.
- When you add product logic, add coverage for it. A green build is not verification.
- If a Rust function is hard to test because it does its own I/O or reads a global,
  add a narrow injection seam (a `&Path`/base-URL parameter, or a `#[cfg(test)]`
  env override) rather than reaching for a mocking framework.
