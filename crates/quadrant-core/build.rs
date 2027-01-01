//! Reads `locales/languages.json` and the translation files beside it, and
//! generates `$OUT_DIR/languages.rs` with every language that meets the
//! shipping threshold.

use std::{
    collections::HashSet,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::{Map, Value};

/// Share of English base keys a community language must translate before it is
/// compiled into the app and listed in Settings.
const MIN_COMPLETION_PERCENT: u8 = 70;

const PLURAL_SUFFIXES: [&str; 6] = ["_zero", "_one", "_two", "_few", "_many", "_other"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogEntry {
    code: String,
    native_name: String,
    plural: String,
    #[serde(default)]
    dotted_i: bool,
    #[serde(default)]
    european_script: bool,
    #[serde(default)]
    sample_letters: String,
    #[serde(default)]
    compact: Option<CompactConfig>,
}

#[derive(Deserialize)]
struct CompactConfig {
    decimal: char,
    units: [String; 4],
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let locales_dir = manifest_dir.join("../../locales");
    let catalog_path = locales_dir.join("languages.json");
    let english_path = locales_dir.join("en.json");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", locales_dir.display());
    println!("cargo:rerun-if-changed={}", catalog_path.display());
    println!("cargo:rerun-if-changed={}", english_path.display());

    let catalog_raw = fs::read_to_string(&catalog_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", catalog_path.display()));
    let catalog: Vec<CatalogEntry> = serde_json::from_str(&catalog_raw)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", catalog_path.display()));

    assert!(
        catalog.first().is_some_and(|first| first.code == "en"),
        "locales/languages.json must list \"en\" first"
    );

    let english_keys = read_base_keys(&english_path);
    let total_base_keys = english_keys.len().max(1);

    let mut seen_codes = HashSet::new();
    let mut shipped = Vec::new();
    for entry in catalog {
        assert!(
            seen_codes.insert(entry.code.clone()),
            "duplicate language code {:?} in locales/languages.json",
            entry.code
        );
        let file = locales_dir.join(format!("{}.json", entry.code));
        if !file.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", file.display());
        let completion = if entry.code == "en" {
            100
        } else {
            let translated = read_base_keys(&file);
            let matched = translated.intersection(&english_keys).count();
            ((matched * 100) / total_base_keys).min(100) as u8
        };
        if entry.code == "en" || completion >= MIN_COMPLETION_PERCENT {
            shipped.push((entry, completion));
        }
    }

    let mut out = String::new();
    writeln!(out, "pub const SHIPPED: &[Language] = &[").unwrap();
    for (entry, completion) in &shipped {
        let plural = plural_variant(&entry.plural);
        let (decimal, units) = match &entry.compact {
            Some(compact) => (
                compact.decimal,
                [
                    compact.units[0].as_str(),
                    compact.units[1].as_str(),
                    compact.units[2].as_str(),
                    compact.units[3].as_str(),
                ],
            ),
            None => ('.', ["K", "M", "B", "T"]),
        };
        writeln!(
            out,
            "    Language {{\n\
             \x20       code: {code:?},\n\
             \x20       native_name: {native:?},\n\
             \x20       plural: PluralRule::{plural},\n\
             \x20       dotted_i: {dotted_i},\n\
             \x20       compact_decimal: {decimal:?},\n\
             \x20       compact_units: {units:?},\n\
             \x20       sample_letters: {sample:?},\n\
             \x20       european_script: {european},\n\
             \x20       completion_percent: {completion},\n\
             \x20   }},",
            code = entry.code,
            native = entry.native_name,
            dotted_i = entry.dotted_i,
            sample = entry.sample_letters,
            european = entry.european_script,
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();

    writeln!(out, "\n#[cfg(feature = \"locale-strings\")]").unwrap();
    writeln!(out, "pub const SHIPPED_STRINGS: &[&str] = &[").unwrap();
    for (entry, _) in &shipped {
        let rel = format!("/../../locales/{}.json", entry.code);
        writeln!(
            out,
            "    include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {rel:?})),"
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();

    let out_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("languages.rs");
    fs::write(&out_path, out).unwrap();
}

fn read_base_keys(path: &Path) -> HashSet<String> {
    let raw = fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let map: Map<String, Value> = serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()));
    map.into_iter()
        .filter_map(|(key, value)| {
            let text = value.as_str()?;
            (!text.trim().is_empty()).then(|| base_key(&key).to_string())
        })
        .collect()
}

fn base_key(key: &str) -> &str {
    for suffix in PLURAL_SUFFIXES {
        if let Some(base) = key.strip_suffix(suffix) {
            return base;
        }
    }
    key
}

fn plural_variant(name: &str) -> &'static str {
    match name {
        "one_other" => "OneOther",
        "one_zero_other" => "OneZeroOther",
        "other" => "Other",
        "east_slavic" => "EastSlavic",
        "polish" => "Polish",
        "west_slavic" => "WestSlavic",
        "romanian" => "Romanian",
        "lithuanian" => "Lithuanian",
        "latvian" => "Latvian",
        "slovenian" => "Slovenian",
        "arabic" => "Arabic",
        "hebrew" => "Hebrew",
        "irish" => "Irish",
        "welsh" => "Welsh",
        other => panic!("unknown plural rule {other:?} in locales/languages.json"),
    }
}
