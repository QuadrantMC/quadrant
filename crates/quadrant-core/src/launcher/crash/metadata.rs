//! The names a mod's jar gives for itself. Only as much of its metadata as it
//! takes to know a mod in a crash.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// A mod as its jar names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Named {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
}

/// The files that have it, in the order they are looked for.
pub(super) const FILES: [&str; 5] = [
    "fabric.mod.json",
    "quilt.mod.json",
    "META-INF/neoforge.mods.toml",
    "META-INF/mods.toml",
    "mcmod.info",
];

/// The mods that the metadata `text`, which was in `file`, tells of.
pub(super) fn read(file: &str, text: &str) -> Vec<Named> {
    if file.ends_with(".toml") {
        return toml(text);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        // Fabric also reads files with line breaks in their texts.
        let find = |pattern: &Regex| pattern.captures(text).map(|found| found[1].to_string());
        let id = find(&JSON_ID);
        return named(id, find(&JSON_NAME), None).into_iter().collect();
    };
    let text = |value: &Value, key: &str| value[key].as_str().map(str::to_string);
    match file {
        "fabric.mod.json" => {
            let own = named(
                text(&value, "id"),
                text(&value, "name"),
                text(&value, "version"),
            );
            let id = own.as_ref().map(|own| own.name.clone());
            let version = own.as_ref().and_then(|own| own.version.clone());
            let provided = value["provides"].as_array().into_iter().flatten();
            let provided = provided.filter_map(|other| {
                named(
                    other.as_str().map(str::to_string),
                    id.clone(),
                    version.clone(),
                )
            });
            own.clone().into_iter().chain(provided).collect()
        }
        "quilt.mod.json" => {
            let loader = &value["quilt_loader"];
            let name = text(&loader["metadata"], "name");
            named(text(loader, "id"), name, text(loader, "version"))
                .into_iter()
                .collect()
        }
        _ => {
            let list = value.as_array().or_else(|| value["modList"].as_array());
            let mods = list.into_iter().flatten();
            mods.filter_map(|one| {
                named(text(one, "modid"), text(one, "name"), text(one, "version"))
            })
            .collect()
        }
    }
}

static JSON_ID: LazyLock<Regex> = LazyLock::new(|| pattern(r#""id"\s*:\s*"([^"]+)""#));
static JSON_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r#""name"\s*:\s*"([^"]+)""#));
/// `modId = "create"`, with either kind of quotes.
static TOML_ENTRY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"^\s*(modId|displayName|version)\s*=\s*(?:"([^"]*)"|'([^']*)')"#));

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// The `[[mods]]` of a `mods.toml`. The other tables use the same keys.
fn toml(text: &str) -> Vec<Named> {
    let mut mods = Vec::new();
    let mut current: Option<[Option<String>; 3]> = None;
    let close = |current: &mut Option<[Option<String>; 3]>, mods: &mut Vec<Named>| {
        if let Some([id, name, version]) = current.take() {
            mods.extend(named(id, name, version));
        }
    };
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            close(&mut current, &mut mods);
            let table: String = line
                .split('#')
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            if table == "[[mods]]" {
                current = Some(Default::default());
            }
        } else if let Some(current) = &mut current
            && let Some(entry) = TOML_ENTRY.captures(line)
        {
            let at = match &entry[1] {
                "modId" => 0,
                "displayName" => 1,
                _ => 2,
            };
            let value = entry.get(2).or(entry.get(3));
            current[at] = value.map(|value| value.as_str().to_string());
        }
    }
    close(&mut current, &mut mods);
    mods
}

fn named(id: Option<String>, name: Option<String>, version: Option<String>) -> Option<Named> {
    let id = id.filter(|id| !id.trim().is_empty())?;
    let name = name.filter(|name| !name.trim().is_empty());
    Some(Named {
        name: super::quoted(&name.unwrap_or_else(|| id.clone())),
        // `${file.jarVersion}` is only known to the loader.
        version: version.filter(|version| !version.is_empty() && !version.contains('$')),
        id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(file: &str, text: &str) -> Vec<(String, String)> {
        let mods = read(file, text).into_iter();
        mods.map(|one| (one.id, one.name)).collect()
    }

    fn pair(id: &str, name: &str) -> (String, String) {
        (id.to_string(), name.to_string())
    }

    #[test]
    fn every_loaders_metadata_names_its_mods() {
        assert_eq!(
            ids(
                "fabric.mod.json",
                r#"{"id": "iris", "name": "Iris Shaders", "provides": ["oculus"]}"#
            ),
            [pair("iris", "Iris Shaders"), pair("oculus", "Iris Shaders")]
        );
        // A line break in a text, which only Fabric takes.
        assert_eq!(
            ids(
                "fabric.mod.json",
                "{\"id\": \"a\", \"description\": \"b\nc\"}"
            ),
            [pair("a", "a")]
        );
        assert_eq!(
            ids(
                "quilt.mod.json",
                r#"{"quilt_loader": {"id": "q", "metadata": {"name": "Q"}}}"#
            ),
            [pair("q", "Q")]
        );
        let toml = "modLoader=\"javafml\"\nversion=\"1\"\n[[mods]] # one\nmodId = \"create\"\n\
            version=\"${file.jarVersion}\"\ndisplayName='Create'\n[[dependencies.create]]\n\
            modId=\"forge\"\n[[ mods ]]\nmodId=\"flywheel\"\nversion=\"0.6\"";
        assert_eq!(
            ids("META-INF/mods.toml", toml),
            [pair("create", "Create"), pair("flywheel", "flywheel")]
        );
        let versions = read("META-INF/mods.toml", toml);
        assert_eq!(versions[0].version, None);
        assert_eq!(versions[1].version.as_deref(), Some("0.6"));
        for text in [
            r#"[{"modid": "jei", "name": "JEI"}]"#,
            r#"{"modList": [{"modid": "jei", "name": "JEI"}]}"#,
        ] {
            assert_eq!(ids("mcmod.info", text), [pair("jei", "JEI")]);
        }
        for text in ["", "null", "[]", "{}", r#"{"id": 1}"#] {
            assert!(ids("fabric.mod.json", text).is_empty(), "{text}");
        }
    }
}
