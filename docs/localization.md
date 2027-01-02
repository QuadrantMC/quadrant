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

Quadrant's project is [`quadrant-for-minecraft`](https://crowdin.com/project/quadrant-for-minecraft) (ID `968357`), under [Crowdin's Open Source License](https://crowdin.com/page/open-source-project-setup-request). It syncs with this repository through Crowdin's own GitHub integration (**Integrations → GitHub**, *Source and translation files mode*), which reads [`crowdin.yml`](../crowdin.yml):

- `next` is the translated branch. Crowdin reads `locales/en.json` from it and proposes translations from the `l10n_next` branch, in a pull request it keeps up to date, every 24 hours.
- Change translations in Crowdin, not in the repository: after the first import, edits made here are not read back.
- Delete `l10n_next` after merging its pull request; Crowdin makes it again.
- Every language in the project gets a file in that pull request, with an empty string for what nobody has translated.

Under **Glossaries**, the project's glossary comes from [`locales/crowdin-glossary.csv`](../locales/crowdin-glossary.csv). Under **Settings → QA Checks**, keep *Variables mismatch* and *Empty translation* enabled.

## Validating locally

```sh
python3 scripts/check-locales.py
python3 scripts/test_check_locales.py
```

A pull request with only translations, such as Crowdin's, gets the first of them alone (`locales.yml`), with a table of the coverage in the job summary. The app's own tests run on it once it is merged into `next`, and on a pull request that changes `en.json` or `languages.json`.
