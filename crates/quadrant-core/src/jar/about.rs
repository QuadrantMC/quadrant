//! What a mod's jar says of itself, in the file that its loader reads.

use std::io::{Read, Seek};

use serde_json::Value;

use super::ranges;
use crate::{archive::Archive, models::ModLoader};

/// The most that one of these files may have.
pub(crate) const MAX_ABOUT: u64 = 1024 * 1024;
const MAX_TEXT: usize = 200;

/// A format, by the file a jar has it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Format {
    Fabric,
    Quilt,
    NeoForge,
    Forge,
    /// Of Minecraft 1.12 and older.
    OldForge,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct About {
    /// The first one is what the jar itself is.
    pub mods: Vec<Named>,
    /// Other ids that it goes by.
    pub provides: Vec<String>,
    /// What it doesn't start without, the game and the loader too: one of these
    /// ids each.
    pub needs: Vec<Vec<String>>,
    /// The versions it asks for of what it needs, the game too, by its id. Any
    /// of the ranges will do.
    pub versions: Vec<(String, Vec<Range>)>,
    /// Whether it only does something to what a player sees and hears.
    pub is_client_only: bool,
}

/// A mod as its jar names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
    pub id: String,
    pub name: Option<String>,
    /// `None` where neither its file nor the jar says it.
    pub version: Option<String>,
}

/// Versions, as the format writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Range {
    Fabric(String),
    Maven(String),
}

impl Range {
    /// Whether it allows `version`. `None` when either can't be read.
    fn allows(&self, version: &str) -> Option<bool> {
        match self {
            Self::Fabric(predicate) => ranges::fabric_allows(predicate, version),
            Self::Maven(range) => ranges::maven_allows(range, version),
        }
    }

    /// Whether `ranges`, any of which would do, are sure not to allow `version`.
    pub fn refuse(ranges: &[Self], version: &str) -> bool {
        !ranges.is_empty() && ranges.iter().all(|it| it.allows(version) == Some(false))
    }
}

impl Named {
    fn new(id: Option<String>, name: Option<String>, version: Option<String>) -> Option<Self> {
        Some(Self {
            id: id?,
            name: name.filter(|name| !name.contains("${")),
            version: version.filter(|version| !version.contains("${")),
        })
    }

    pub fn name(&self) -> &str {
        self.name.as_ref().unwrap_or(&self.id)
    }
}

impl About {
    /// What a jar says to `loader`, or else to another one.
    pub fn read(archive: &mut Archive<impl Read + Seek>, loader: ModLoader) -> Option<Self> {
        Format::in_order_for(loader)
            .into_iter()
            .find_map(|format| format.read_in(archive))
    }

    /// The Minecraft versions it asks for.
    pub fn minecraft(&self) -> &[Range] {
        let mut versions = self.versions.iter();
        versions
            .find(|(id, _)| id.eq_ignore_ascii_case("minecraft"))
            .map_or(&[], |(_, ranges)| ranges)
    }
}

impl Format {
    pub const ALL: [Self; 5] = Self::in_order_for(ModLoader::Fabric);

    pub const fn file(self) -> &'static str {
        match self {
            Self::Fabric => "fabric.mod.json",
            Self::Quilt => "quilt.mod.json",
            Self::NeoForge => "META-INF/neoforge.mods.toml",
            Self::Forge => "META-INF/mods.toml",
            Self::OldForge => "mcmod.info",
        }
    }

    /// The ones that `loader` reads first. A jar for several loaders says for
    /// each what it needs there.
    pub const fn in_order_for(loader: ModLoader) -> [Self; 5] {
        use Format::{Fabric, Forge, NeoForge, OldForge, Quilt};
        match loader {
            ModLoader::Quilt => [Quilt, Fabric, NeoForge, Forge, OldForge],
            ModLoader::NeoForge => [NeoForge, Forge, OldForge, Fabric, Quilt],
            ModLoader::Forge => [Forge, OldForge, NeoForge, Fabric, Quilt],
            _ => [Fabric, Quilt, NeoForge, Forge, OldForge],
        }
    }

    /// What the jar's file of this format says, if it has one that can be read.
    pub fn read_in(self, archive: &mut Archive<impl Read + Seek>) -> Option<About> {
        let mut about = self.read(&archive.read_up_to(self.file(), MAX_ABOUT).ok()??)?;
        if matches!(self, Self::NeoForge | Self::Forge)
            && let Some(own) = about.mods.first_mut()
            && own.version.is_none()
        {
            own.version = jar_version(archive);
        }
        Some(about)
    }

    /// `None` for a file that names no mod.
    pub fn read(self, contents: &[u8]) -> Option<About> {
        let text = String::from_utf8_lossy(contents);
        let text = text.trim_start_matches('\u{feff}');
        let about = match self {
            Self::Fabric => fabric(&json(text)?),
            Self::Quilt => quilt(&json(text)?),
            Self::NeoForge | Self::Forge => match toml::from_str(text) {
                Ok(file) => forge(&file),
                Err(_) => About {
                    mods: mods_by_line(text),
                    ..About::default()
                },
            },
            Self::OldForge => old_forge(&json(text)?),
        };
        (!about.mods.is_empty()).then_some(about)
    }
}

/// The version that a Forge mod means with `${file.jarVersion}`.
fn jar_version(archive: &mut Archive<impl Read + Seek>) -> Option<String> {
    let manifest = archive
        .read_up_to("META-INF/MANIFEST.MF", MAX_ABOUT)
        .ok()??;
    let manifest = String::from_utf8_lossy(&manifest);
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("Implementation-Version:"))?;
    Some(version.trim().to_string())
}

/// Loaders accept line breaks inside texts, which JSON doesn't.
fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&text.replace(char::is_control, " ")))
        .ok()
}

/// One that says something, and not more than anybody would read.
fn text(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.chars().take(MAX_TEXT).collect())
}

fn text_of(value: &Value) -> Option<String> {
    text(value.as_str()?)
}

/// A list, or the one thing that would be in it.
fn list(value: &Value) -> &[Value] {
    match value {
        Value::Null => &[],
        Value::Array(list) => list,
        value => std::slice::from_ref(value),
    }
}

fn fabric(file: &Value) -> About {
    let own = Named::new(
        text_of(&file["id"]),
        text_of(&file["name"]),
        text_of(&file["version"]),
    );
    let needs = || file["depends"].as_object().into_iter().flatten();
    About {
        mods: own.into_iter().collect(),
        provides: list(&file["provides"]).iter().filter_map(text_of).collect(),
        needs: needs().map(|(id, _)| vec![id.clone()]).collect(),
        versions: needs()
            .map(|(id, wanted)| (id.clone(), ranges(wanted)))
            .collect(),
        is_client_only: file["environment"] == "client",
    }
}

fn ranges(value: &Value) -> Vec<Range> {
    let versions = list(value).iter().filter_map(text_of);
    versions.map(Range::Fabric).collect()
}

fn quilt(file: &Value) -> About {
    /// `"id"`, `{"id": "id"}`, and either with the Maven group before it.
    fn id(value: &Value) -> Option<String> {
        let id = value.as_str().or_else(|| value["id"].as_str())?;
        text(id.rsplit(':').next().unwrap_or(id))
    }
    /// The ids of which one is enough: a list says so, and what it needs
    /// `unless` something else is there does too.
    fn any_of(value: &Value) -> Vec<String> {
        let ids = |value| [id(value), id(&value["unless"])];
        list(value).iter().flat_map(ids).flatten().collect()
    }
    let loader = &file["quilt_loader"];
    let own = Named::new(
        text_of(&loader["id"]),
        text_of(&loader["metadata"]["name"]),
        text_of(&loader["version"]),
    );
    let depends = list(&loader["depends"]).iter();
    let needed = depends.filter(|need| need["optional"] != true);
    let versions = needed
        .clone()
        .filter_map(|need| Some((id(need)?, ranges(&need["versions"]))));
    About {
        mods: own.into_iter().collect(),
        provides: list(&loader["provides"]).iter().filter_map(id).collect(),
        versions: versions.collect(),
        needs: needed.map(any_of).collect(),
        is_client_only: file["minecraft"]["environment"] == "client",
    }
}

fn forge(file: &toml::Table) -> About {
    fn tables(value: Option<&toml::Value>) -> impl Iterator<Item = &toml::Table> {
        let list = value.and_then(toml::Value::as_array).into_iter().flatten();
        list.filter_map(toml::Value::as_table)
    }
    let field = |table: &toml::Table, key: &str| text(table.get(key)?.as_str()?);
    let is = |table: &toml::Table, key: &str, wanted: &str| {
        field(table, key).map(|value| value.eq_ignore_ascii_case(wanted))
    };
    let is_needed = |need: &&toml::Table| {
        let is_mandatory = || need.get("mandatory").and_then(toml::Value::as_bool);
        is(need, "type", "required")
            .or_else(is_mandatory)
            .unwrap_or(true)
            && is(need, "side", "server") != Some(true)
    };
    let of_mods = file.get("dependencies").and_then(toml::Value::as_table);
    let of_mods = of_mods.into_iter().flat_map(|table| table.values());
    let needs: Vec<_> = of_mods
        .flat_map(|needs| tables(Some(needs)))
        .filter(is_needed)
        .collect();
    let versions = needs.iter().filter_map(|need| {
        let range = field(need, "versionRange").map(Range::Maven);
        Some((field(need, "modId")?, range.into_iter().collect()))
    });
    let mods = tables(file.get("mods")).filter_map(|it| {
        Named::new(
            field(it, "modId"),
            field(it, "displayName"),
            field(it, "version"),
        )
    });
    About {
        mods: mods.collect(),
        provides: Vec::new(),
        versions: versions.collect(),
        needs: needs
            .iter()
            .filter_map(|need| Some(vec![field(need, "modId")?]))
            .collect(),
        is_client_only: false,
    }
}

fn old_forge(file: &Value) -> About {
    let mods = file.as_array().or_else(|| file["modList"].as_array());
    let mods = mods.into_iter().flatten().filter_map(|it| {
        Named::new(
            text_of(&it["modid"]),
            text_of(&it["name"]),
            text_of(&it["version"]),
        )
    });
    About {
        mods: mods.collect(),
        ..About::default()
    }
}

/// The `[[mods]]` of a file that is no TOML, which Forge reads all the same.
fn mods_by_line(file: &str) -> Vec<Named> {
    const KEYS: [&str; 3] = ["modId", "displayName", "version"];
    let mut mods: Vec<[Option<String>; 3]> = Vec::new();
    let mut is_mod = false;
    for line in file.lines() {
        if line.trim_start().starts_with('[') {
            let table = line.split('#').next().unwrap_or_default();
            is_mod = table.split_whitespace().collect::<String>() == "[[mods]]";
            if is_mod {
                mods.push(Default::default());
            }
        } else if is_mod
            && let Some((key, value)) = line.split_once('=')
            && let Some(at) = KEYS.iter().position(|it| *it == key.trim())
            && let Some(current) = mods.last_mut()
        {
            let value = value.trim_start();
            let quote = value.chars().next().filter(|it| matches!(it, '"' | '\''));
            current[at] = quote.and_then(|quote| text(value[1..].split(quote).next()?));
        }
    }
    mods.into_iter()
        .filter_map(|[id, name, version]| Named::new(id, name, version))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needs(about: &About) -> Vec<String> {
        about.needs.iter().map(|need| need.join("|")).collect()
    }

    fn names(about: &About) -> Vec<(&str, &str, Option<&str>)> {
        let mods = about.mods.iter();
        mods.map(|it| (it.id.as_str(), it.name(), it.version.as_deref()))
            .collect()
    }

    #[test]
    fn a_fabric_mod_may_break_its_texts_over_lines() {
        let about = Format::Fabric
            .read(
                "\u{feff}{\"id\":\"Iris\",\"name\":\"Iris Shaders\",\"version\":\"1.8\",\
                 \"description\":\"two\nlines\",\"environment\":\"client\",\
                 \"provides\":[\"shaders\"],\
                 \"depends\":{\"minecraft\":[\"1.21\",\"1.21.1\"],\"sodium\":[\"0.6\"]},\
                 \"recommends\":{\"modmenu\":\"*\"},\"breaks\":{\"optifabric\":\"*\"}}"
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(names(&about), [("Iris", "Iris Shaders", Some("1.8"))]);
        assert_eq!(about.provides, ["shaders"]);
        assert_eq!(needs(&about), ["minecraft", "sodium"]);
        let versions = ["1.21", "1.21.1"].map(|it| Range::Fabric(it.into()));
        assert_eq!(about.minecraft(), versions);
        assert!(about.is_client_only);
        for nonsense in ["", "not json", "null", "[]", "{}", r#"{"id": 1}"#] {
            assert_eq!(Format::Fabric.read(nonsense.as_bytes()), None, "{nonsense}");
        }
    }

    #[test]
    fn a_quilt_mod_can_do_with_one_of_several() {
        let about = Format::Quilt
            .read(
                br#"{"schema_version":1,"quilt_loader":{
                "id":"example","metadata":{"name":"Example"},"version":"${version}",
                "provides":["other",{"id":"third","version":"1"}],
                "depends":[
                    {"id":"minecraft","versions":">=1.20"},
                    "org.example:plain",
                    {"id":"nice","optional":true},
                    ["a",{"id":"b"}],
                    {"id":"qsl","unless":"fabric-api"}
                ]}}"#,
            )
            .unwrap();
        assert_eq!(names(&about), [("example", "Example", None)]);
        assert_eq!(about.provides, ["other", "third"]);
        assert_eq!(
            needs(&about),
            ["minecraft", "plain", "a|b", "qsl|fabric-api"]
        );
        assert_eq!(about.minecraft(), [Range::Fabric(">=1.20".into())]);
    }

    #[test]
    fn forge_and_neoforge_say_differently_what_is_optional() {
        let forge = Format::Forge
            .read(
                br#"
modLoader="javafml"
version="1"
[[mods]] # one
modId="create"
displayName='Create'
version="${file.jarVersion}"
[[mods]]
modId="ponder"
version="0.6"
[[dependencies.create]]
modId="minecraft"
mandatory=true
versionRange="[1.20.1]"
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
        assert_eq!(
            names(&forge),
            [
                ("create", "Create", None),
                ("ponder", "ponder", Some("0.6"))
            ]
        );
        assert_eq!(needs(&forge), ["minecraft", "Flywheel"]);
        assert_eq!(forge.minecraft(), [Range::Maven("[1.20.1]".into())]);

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
    fn older_and_damaged_files_still_name_their_mods() {
        let damaged = b"license=\n[[ mods ]]\nmodId = \"create\"\n\
            displayName='Create'\n[[dependencies.create]]\nmodId=\"forge\"";
        let about = Format::Forge.read(damaged).unwrap();
        assert_eq!(names(&about), [("create", "Create", None)]);
        assert_eq!(Format::Forge.read(b"= nonsense"), None);
        for text in [
            r#"[{"modid": "jei", "name": "JEI"}]"#,
            r#"{"modList": [{"modid": "jei", "name": "JEI"}]}"#,
        ] {
            let about = Format::OldForge.read(text.as_bytes()).unwrap();
            assert_eq!(names(&about), [("jei", "JEI", None)]);
        }
    }
}
