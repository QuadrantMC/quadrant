//! The files in which a jar says what mod it is, one format per loader.

use serde_json::Value;

use crate::models::ModLoader;

/// What the jar of a mod brings and needs, by the ids mods have in jars.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct JarMod {
    name: Option<String>,
    /// Lowercase ids, those of the jars inside it too.
    pub brings: Vec<String>,
    pub needs: Vec<Need>,
}

/// Something a mod needs: one of these ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Need(Vec<String>);

impl Need {
    fn new(ids: impl IntoIterator<Item = String>) -> Option<Self> {
        let ids: Vec<_> = ids.into_iter().map(|id| id.to_lowercase()).collect();
        let is_loaders = ids.iter().any(|id| LOADERS_OWN.contains(&id.as_str()));
        (!ids.is_empty() && !is_loaders).then_some(Self(ids))
    }

    pub fn name(&self) -> &str {
        &self.0[0]
    }
}

/// What the game and the loaders bring, which no pack holds a file of.
const LOADERS_OWN: [&str; 14] = [
    "minecraft",
    "java",
    "mixinextras",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "fml",
    "fmlloader",
    "javafml",
    "lowcodefml",
    "mcp",
    "mixin",
];

impl JarMod {
    pub fn brings(&self, need: &Need) -> bool {
        need.0.iter().any(|id| self.brings.contains(id))
    }

    /// What to call it: the name in the pack's list, or else the jar's own.
    pub fn name_or(&self, listed: &str, fallback: &str) -> String {
        let own = self.name.as_deref().unwrap_or(fallback);
        if listed.trim().is_empty() {
            own
        } else {
            listed
        }
        .to_string()
    }

    /// Drops what it needs and brings itself.
    pub fn settle(&mut self) {
        let mut needs = std::mem::take(&mut self.needs);
        needs.retain(|need| !self.brings(need));
        self.needs = needs;
    }
}

/// A format, by the file a jar has it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Format {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

impl Format {
    pub fn file(self) -> &'static str {
        match self {
            Self::Fabric => "fabric.mod.json",
            Self::Quilt => "quilt.mod.json",
            Self::Forge => "META-INF/mods.toml",
            Self::NeoForge => "META-INF/neoforge.mods.toml",
        }
    }

    /// All of them, the ones that `loader` reads first. A jar for several
    /// loaders says for each what it needs there.
    pub fn in_order_for(loader: ModLoader) -> [Self; 4] {
        use Format::{Fabric, Forge, NeoForge, Quilt};
        match loader {
            ModLoader::Quilt => [Quilt, Fabric, NeoForge, Forge],
            ModLoader::NeoForge => [NeoForge, Forge, Fabric, Quilt],
            ModLoader::Forge => [Forge, NeoForge, Fabric, Quilt],
            _ => [Fabric, Quilt, NeoForge, Forge],
        }
    }

    /// What a file of this format says, or `None` for one that is damaged.
    pub fn read(self, contents: &[u8]) -> Option<JarMod> {
        let text = String::from_utf8_lossy(contents);
        let text = text.trim_start_matches('\u{feff}');
        match self {
            Self::Fabric => fabric(&json(text)?),
            Self::Quilt => quilt(&json(text)?),
            Self::Forge | Self::NeoForge => forge(&toml::from_str(text).ok()?),
        }
    }
}

/// Loaders accept line breaks inside texts, which JSON doesn't.
fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&text.replace(char::is_control, " ")))
        .ok()
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(ToString::to_string)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn jar_mod(name: Option<String>, brings: Vec<String>, needs: Vec<Need>) -> JarMod {
    JarMod {
        name: name.filter(|name| !name.trim().is_empty()),
        brings: brings.into_iter().map(|id| id.to_lowercase()).collect(),
        needs,
    }
}

fn fabric(file: &Value) -> Option<JarMod> {
    let mut brings = vec![text(&file["id"])?];
    brings.extend(list(&file["provides"]).iter().filter_map(text));
    let needs = file["depends"].as_object().into_iter().flatten();
    let needs = needs.filter_map(|(id, _)| Need::new([id.clone()]));
    Some(jar_mod(text(&file["name"]), brings, needs.collect()))
}

fn quilt(file: &Value) -> Option<JarMod> {
    /// `"id"`, `{"id": "id"}`, and either with the Maven group before it.
    fn id(value: &Value) -> Option<String> {
        let id = value.as_str().or_else(|| value["id"].as_str())?;
        Some(id.rsplit(':').next().unwrap_or(id).to_string())
    }
    /// The ids of which one is enough: a list says so, and what it needs
    /// `unless` something else is there does too.
    fn any_of(value: &Value) -> Vec<String> {
        let one_of = value
            .as_array()
            .map_or(std::slice::from_ref(value), |all| all);
        one_of
            .iter()
            .flat_map(|value| [id(value), id(&value["unless"])])
            .flatten()
            .collect()
    }
    let loader = &file["quilt_loader"];
    let mut brings = vec![text(&loader["id"])?];
    brings.extend(list(&loader["provides"]).iter().filter_map(id));
    let needs = list(&loader["depends"])
        .iter()
        .filter(|need| need["optional"] != Value::Bool(true))
        .filter_map(|need| Need::new(any_of(need)));
    let name = text(&loader["metadata"]["name"]);
    Some(jar_mod(name, brings, needs.collect()))
}

fn forge(file: &toml::Table) -> Option<JarMod> {
    let mods: Vec<_> = file.get("mods")?.as_array()?.iter().collect();
    let field = |table: &toml::Value, key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(ToString::to_string)
    };
    let brings: Vec<_> = mods.iter().filter_map(|it| field(it, "modId")).collect();
    let name = mods.first().and_then(|it| field(it, "displayName"));
    let is_needed = |need: &toml::Value| {
        let is_required = match field(need, "type") {
            Some(kind) => kind.eq_ignore_ascii_case("required"),
            None => need.get("mandatory").and_then(toml::Value::as_bool) != Some(false),
        };
        let is_servers =
            field(need, "side").is_some_and(|side| side.eq_ignore_ascii_case("server"));
        is_required && !is_servers
    };
    let dependencies = file.get("dependencies").and_then(toml::Value::as_table);
    let needs = dependencies
        .into_iter()
        .flat_map(|table| table.values())
        .filter_map(toml::Value::as_array)
        .flatten()
        .filter(|need| is_needed(need))
        .filter_map(|need| Need::new([field(need, "modId")?]));
    Some(jar_mod(name, brings, needs.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needs(jar: &JarMod) -> Vec<String> {
        jar.needs.iter().map(|need| need.0.join("|")).collect()
    }

    #[test]
    fn a_fabric_mod_may_break_its_texts_over_lines() {
        let jar = Format::Fabric
            .read(
                "\u{feff}{\"id\":\"Iris\",\"name\":\"Iris\",\"description\":\"two\nlines\",\
                 \"provides\":[\"shaders\"],\"depends\":{\"sodium\":[\"0.6\"],\"java\":\">=17\"},\
                 \"recommends\":{\"modmenu\":\"*\"},\"breaks\":{\"optifabric\":\"*\"}}"
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(jar.brings, ["iris", "shaders"]);
        assert_eq!(needs(&jar), ["sodium"]);
        assert_eq!(jar.name_or("", "file.jar"), "Iris");
        assert_eq!(jar.name_or("Listed", "file.jar"), "Listed");
        assert!(Format::Fabric.read(b"not json").is_none());
        assert!(Format::Fabric.read(b"[]").is_none());
    }

    #[test]
    fn a_quilt_mod_can_do_with_one_of_several() {
        let jar = Format::Quilt
            .read(
                br#"{"schema_version":1,"quilt_loader":{
                "id":"example","metadata":{"name":"Example"},
                "provides":["other",{"id":"third","version":"1"}],
                "depends":[
                    "minecraft",
                    "org.example:plain",
                    {"id":"versioned","versions":">=1"},
                    {"id":"nice","optional":true},
                    ["a",{"id":"b"}],
                    {"id":"qsl","unless":"fabric-api"}
                ]}}"#,
            )
            .unwrap();
        assert_eq!(jar.brings, ["example", "other", "third"]);
        assert_eq!(needs(&jar), ["plain", "versioned", "a|b", "qsl|fabric-api"]);
    }

    #[test]
    fn forge_and_neoforge_say_differently_what_is_optional() {
        let forge = Format::Forge
            .read(
                br#"
modLoader="javafml"
[[mods]]
modId="create"
displayName="Create"
version="${file.jarVersion}"
[[mods]]
modId="ponder"
[[dependencies.create]]
modId="forge"
mandatory=true
[[dependencies.create]]
modId="Flywheel"
mandatory=true
side="CLIENT"
[[dependencies.create]]
modId="jei"
mandatory=false
[[dependencies.create]]
modId="serverthing"
mandatory=true
side="SERVER"
"#,
            )
            .unwrap();
        assert_eq!(forge.brings, ["create", "ponder"]);
        assert_eq!(needs(&forge), ["flywheel"]);

        let neoforge = Format::NeoForge
            .read(
                br#"
[[mods]]
modId="create"
[[dependencies.create]]
modId="flywheel"
[[dependencies.create]]
modId="sable"
type="required"
[[dependencies.create]]
modId="jei"
type="optional"
[[dependencies.create]]
modId="rubidium"
type="incompatible"
"#,
            )
            .unwrap();
        assert_eq!(needs(&neoforge), ["flywheel", "sable"]);
    }

    #[test]
    fn a_jar_does_not_need_what_it_brings() {
        let mut jar = Format::Fabric
            .read(br#"{"id":"a","provides":["b"],"depends":{"b":"*","c":"*"}}"#)
            .unwrap();
        jar.settle();
        assert_eq!(needs(&jar), ["c"]);
    }
}
