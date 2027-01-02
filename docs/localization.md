# Localization

Quadrant is translated by the community on [Crowdin](https://translate.usequadrant.dev).
Source strings live in [`locales/en.json`](../locales/en.json) in i18next flat JSON format (`{{placeholder}}` variables and `_one` / `_two` / `_few` / `_many` / `_other` CLDR plural suffixes). Crowdin drops an English `_zero` form, and a bare key beside plural forms, so give each of those a key of its own; `scripts/check-locales.py` refuses them.

## How languages work in the app

- **Catalog (`locales/languages.json`)**: single source of truth for every language Quadrant knows about — its BCP-47 code, native name, CLDR cardinal plural rule, dotted-I casing rule (Turkish / Azerbaijani), compact count units (`1.5K`, `1,5 тис.`), sample letters for font-coverage checks in Settings, and whether the Launcher theme's European-subsetted fonts cover its script.
- **Automatic discovery (`crates/quadrant-core/build.rs`)**: at build time, Quadrant scans `locales/*.json` against `locales/languages.json`. English is always shipped; any other cataloged language whose file exists and translates at least **70%** of English's base keys (`MIN_COMPLETION_PERCENT`) is compiled in and listed in Settings automatically, with no Rust changes required.
- **Fallback chain**: untranslated keys (or missing plural forms) fall back to English cleanly at runtime, so partial translations never show raw keys.
- **Regional matching**: BCP-47 and POSIX locale tags match exact `lang-region` first (`pt-BR`, `pt-PT`, `zh-CN`, `zh-TW`, `es-419`, `sr-Latn`), then script/region aliases (`zh-Hans` → `zh-CN`, `zh-Hant` / `zh-HK` → `zh-TW`, `es-MX` → `es-419`, `no` → `nb`), then the base language (`uk-UA` → `uk`, `tr_TR.UTF-8` → `tr`), and finally English.

## Adding a new language

1. If the language isn't already in [`locales/languages.json`](../locales/languages.json), add an entry with its BCP-47 `code`, `nativeName`, and CLDR `plural` rule (`one_other`, `one_zero_other`, `other`, `east_slavic`, `polish`, `west_slavic`, `romanian`, `lithuanian`, `latvian`, `slovenian`, `arabic`, `hebrew`, `irish`, or `welsh`).
2. If Crowdin uses a different two-letter code for that variant (e.g., `pt-BR`, `zh-CN`, `es-419`), add the mapping under `languages_mapping.two_letters_code` in [`crowdin.yml`](../crowdin.yml).
3. Enable the target language in Crowdin. Once Crowdin's PR lands `locales/<code>.json` and reaches 70% coverage, the next build ships it automatically.

> Note: Right-to-left (RTL) languages such as Arabic and Hebrew are intentionally omitted from Crowdin until GPUI layout mirroring is wired up.

## Guidelines for translators

- **Keep placeholders intact**: never translate, rename, or remove `{{name}}` placeholders. CI (`scripts/check-locales.py` and `cargo test`) rejects any mismatch.
- **Do not translate product and brand names**: `Quadrant`, `Quadrant ID`, `Quadrant Sync`, `Quadrant Share`, `quadrantmc`, `Minecraft`, `Modrinth`, `CurseForge`, `Prism Launcher`, `Fabric`, `Forge`, `NeoForge`, `Quilt`, `Legacy Fabric`, `Ornithe`, `Babric`, `Zink`, `Discord`, `KRunner`, `Flatpak`, `Claude Code`, `Codex`, `opencode`, `mclo.gs`.
- **Never call Quadrant's games "instances"**: the word *instance* is reserved strictly for Prism Launcher instances (keys starting with `prism` or `errorPrism`). Refer to Quadrant's own entries as games or modpacks.
- **Keep button and tab labels concise**: many labels sit in fixed pills or narrow buttons; prefer short natural phrases.

## Setting up Crowdin (maintainers)

Quadrant syncs with Crowdin through [`.github/workflows/crowdin.yml`](../.github/workflows/crowdin.yml) (`crowdin/github-action@v3`) rather than Crowdin's native GitHub branch integration. This avoids Crowdin's branch API limits on Free accounts and keeps credentials in GitHub Actions secrets.

1. Create a public **File-based** project on [Crowdin](https://crowdin.com) (Quadrant's is [`quadrant-for-minecraft`](https://crowdin.com/project/quadrant-for-minecraft), project ID `968357`), source language **English**, and apply for [Crowdin's Open Source License](https://crowdin.com/page/open-source-project-setup-request).
2. Create a Crowdin Personal Access Token at **Account Settings → API** with scopes: *Projects (Read)*, *Translation Status (Read)*, *Source files & strings (Read & Write)*, and *Translations (Read & Write)*.
3. In GitHub **Settings → Secrets and variables → Actions**, add:
   - `CROWDIN_PERSONAL_TOKEN` — your Personal Access Token.
   - `CROWDIN_PROJECT_ID` *(optional)* — overrides `project_id` in [`crowdin.yml`](../crowdin.yml) (`968357`).
4. In GitHub **Settings → Actions → General → Workflow permissions**, enable **"Allow GitHub Actions to create and approve pull requests"**.
   - Note: pull requests created with the default `GITHUB_TOKEN` do not auto-trigger CI checks (`validate.yml`). Close and reopen the PR (or switch to a GitHub App token) to run CI on it.
5. Push these files to `next`, then run the **Crowdin** workflow manually from the Actions tab:
   - First with **`dryrun: true`** to verify `locales/en.json` and translation paths without touching Crowdin.
   - Then with **`dryrun: false`** and **`upload_translations: true`** once to seed Crowdin with the existing `locales/uk.json` and `locales/tr.json`.
6. Under **Resources → Glossaries** in Crowdin, import [`locales/crowdin-glossary.csv`](../locales/crowdin-glossary.csv) (columns: `Term`, `Description`, `Part of speech`).
7. Under **Settings → QA Checks**, keep *Variables mismatch* and *Empty translation* enabled.
8. Optionally upload PNGs from `Screenshots/` (or `scripts/screenshots-linux.sh`) under **Screenshots** so translators see UI context.

> Once Crowdin's Open Source License is approved, unlimited words and languages unlock on project `968357`, and `.github/workflows/crowdin.yml` continues working with zero changes.

## Validating locally

```sh
python3 scripts/check-locales.py
python3 scripts/test_check_locales.py
```

CI runs both on every pull request (including Crowdin sync PRs) and posts a translation coverage table to the GitHub Actions job summary.
