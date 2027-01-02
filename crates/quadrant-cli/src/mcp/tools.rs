//! What an assistant can do with Quadrant. Each tool is a command of
//! `quadrantmc` with the arguments in a schema, so what a tool does, refuses
//! and answers is the command's doing. A value is passed on as `--name=value` or
//! behind `--`, where it can't be taken for an option.
//!
//! Left out on purpose is what reaches other people (sharing, syncing,
//! uploading, friends), what is about an account, and the settings. A modpack
//! that is in Quadrant Sync already is pushed after a change as after any other,
//! which the server tells the assistant.

use std::{borrow::Cow, sync::Arc};

use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use schemars::{JsonSchema, SchemaGenerator, generate::SchemaSettings};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

use crate::hidden::Feature;

/// What a tool does to the user's things, which the assistant goes by when it
/// decides whether to ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Reads,
    Adds,
    /// Replaces or takes away something.
    Changes,
}

pub struct Offered {
    pub name: &'static str,
    title: &'static str,
    about: &'static str,
    pub effect: Effect,
    /// The feature it comes with, without which it isn't there.
    pub feature: Option<Feature>,
    schema: fn() -> JsonObject,
    words: fn(Value) -> serde_json::Result<Vec<String>>,
    /// Takes out of the answer what only costs the assistant room.
    pub trim: fn(&mut Value),
}

impl Offered {
    /// The command it stands for, or why the arguments don't make one.
    pub fn words(&self, arguments: JsonObject) -> Result<Vec<String>, String> {
        (self.words)(Value::Object(arguments)).map_err(|error| error.to_string())
    }

    pub fn described(&self) -> Tool {
        let hints = ToolAnnotations::with_title(self.title)
            .read_only(self.effect == Effect::Reads)
            .destructive(self.effect == Effect::Changes);
        Tool::new(
            self.name,
            Cow::Borrowed(self.about),
            Arc::new((self.schema)()),
        )
        .with_annotations(hints)
    }
}

/// The arguments of a tool.
trait Arguments: DeserializeOwned + JsonSchema {
    fn words(self) -> Words;
}

/// A command in the making: options first, then what stands on its own.
struct Words {
    options: Vec<String>,
    values: Vec<String>,
}

impl Words {
    fn of(command: &str) -> Self {
        Self {
            options: command.split(' ').map(str::to_string).collect(),
            values: Vec::new(),
        }
    }

    fn value(mut self, value: impl Into<String>) -> Self {
        self.values.push(value.into());
        self
    }

    fn values(mut self, values: Vec<String>) -> Self {
        self.values.extend(values);
        self
    }

    fn option(mut self, name: &str, value: Option<impl ToString>) -> Self {
        let value = value.map(|value| format!("--{name}={}", value.to_string()));
        self.options.extend(value);
        self
    }

    fn flag(mut self, name: &str, on: bool) -> Self {
        self.options.extend(on.then(|| format!("--{name}")));
        self
    }

    fn finish(self) -> Vec<String> {
        let mut words = self.options;
        if !self.values.is_empty() {
            words.push("--".to_string());
            words.extend(self.values);
        }
        words
    }
}

fn schema<A: Arguments>() -> JsonObject {
    // Without references, which not every assistant follows.
    let settings = SchemaSettings::draft2020_12().with(|it| it.inline_subschemas = true);
    let schema = SchemaGenerator::new(settings).into_root_schema_for::<A>();
    let mut schema = match schema.to_value() {
        Value::Object(schema) => schema,
        _ => JsonObject::new(),
    };
    schema.remove("title");
    schema.remove("$schema");
    schema
        .entry("properties")
        .or_insert_with(|| JsonObject::new().into());
    schema
}

fn words<A: Arguments>(arguments: Value) -> serde_json::Result<Vec<String>> {
    Ok(serde_json::from_value::<A>(arguments)?.words().finish())
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// Tools with no arguments but their command.
macro_rules! plain_commands {
    ($($name:ident => $command:literal),* $(,)?) => {$(
        #[derive(Deserialize, JsonSchema)]
        #[serde(transparent)]
        struct $name(Nothing);

        impl Arguments for $name {
            fn words(self) -> Words {
                let Nothing {} = self.0;
                Words::of($command)
            }
        }
    )*};
}

plain_commands! {
    MinecraftVersions => "versions",
    ClearApplied => "modpack clear",
}
#[cfg(feature = "launcher")]
plain_commands! {
    ListInstances => "instance list",
}

/// Tools whose arguments are fields, and the command those make.
macro_rules! commands {
    ($($(#[$about:meta])* $name:ident {
        $($(#[$field_about:meta])* $field:ident: $type:ty),* $(,)?
    } => $words:expr;)*) => {$(
        $(#[$about])*
        #[derive(Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        struct $name {
            $($(#[$field_about])* $field: $type,)*
        }

        impl Arguments for $name {
            fn words(self) -> Words {
                let Self { $($field),* } = self;
                $words
            }
        }
    )*};
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Site {
    Modrinth,
    Curseforge,
}

impl Site {
    fn name(&self) -> &'static str {
        match self {
            Self::Modrinth => "modrinth",
            Self::Curseforge => "curseforge",
        }
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Mod,
    Resourcepack,
    Shaderpack,
    Modpack,
    Datapack,
}

impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Resourcepack => "resourcepack",
            Self::Shaderpack => "shaderpack",
            Self::Modpack => "modpack",
            Self::Datapack => "datapack",
        }
    }
}

commands! {
    ListModpacks {
        /// Only modpacks with this text in their name, version, loader, note or tags.
        query: Option<String>,
    } => Words::of("modpack list").option("query", query);

    ShowModpack {
        modpack: String,
    } => Words::of("modpack show --no-details").value(modpack);

    ModpackUpdates {
        modpack: String,
    } => Words::of("modpack updates").value(modpack);

    ModpackHistory {
        modpack: String,
        /// Show what going back to before this change would change now.
        point: Option<u32>,
    } => Words::of("modpack history").value(modpack).values(point.iter().map(u32::to_string).collect());

    CompareModpacks {
        modpack: String,
        /// The other modpack on this computer.
        with: String,
    } => Words::of("modpack compare").value(modpack).value(with);

    Search {
        /// What to look for, each searched for on its own. Leave it out to
        /// list the most popular.
        queries: Option<Vec<String>>,
        /// What kind of project. A mod when left out.
        kind: Option<Kind>,
        /// Only this site. Both that are turned on when left out.
        source: Option<Site>,
        /// Only what fits this modpack's Minecraft version and mod loader.
        modpack: Option<String>,
        /// Such as 1.21.1. Leave it out with a modpack.
        minecraft_version: Option<String>,
        /// Such as fabric, neoforge, forge or quilt. Leave it out with a modpack.
        loader: Option<String>,
        /// How many results at most. 10 when left out.
        limit: Option<u32>,
        /// Skip this many results of each site.
        offset: Option<u32>,
    } => Words::of("mod search")
        .option("type", kind.map(|kind| kind.name()))
        .option("source", source.map(|site| site.name()))
        .option("modpack", modpack)
        .option("version", minecraft_version)
        .option("loader", loader)
        .option("limit", Some(limit.unwrap_or(10)))
        .option("offset", offset)
        .values(queries.unwrap_or_default());

    ProjectInfo {
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
    } => Words::of("mod info").option("source", source.map(|site| site.name())).values(ids);

    ProjectFiles {
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
        minecraft_version: Option<String>,
        loader: Option<String>,
        /// Skip this many files. One call lists up to 50 of each project.
        offset: Option<u32>,
    } => Words::of("mod files")
        .option("source", source.map(|site| site.name()))
        .option("version", minecraft_version)
        .option("loader", loader)
        .option("offset", offset)
        .values(ids);

    ProjectDependencies {
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
        minecraft_version: Option<String>,
        loader: Option<String>,
    } => Words::of("mod deps")
        .option("source", source.map(|site| site.name()))
        .option("version", minecraft_version)
        .option("loader", loader)
        .values(ids);

    Changelog {
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
        /// Everything since the files this modpack has.
        modpack: Option<String>,
        /// This file, as project_files lists it, with one id. The newest when
        /// left out.
        file_id: Option<String>,
    } => Words::of("mod changelog")
        .option("source", source.map(|site| site.name()))
        .option("modpack", modpack)
        .option("file-id", file_id)
        .values(ids);

    ModNeeds {
        modpack: String,
        /// Ids of mods in the modpack.
        ids: Vec<String>,
    } => Words::of("mod needs").value(modpack).values(ids);

    PlanInstall {
        modpack: String,
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
    } => Words::of("mod install --dry-run")
        .option("modpack", Some(modpack))
        .option("source", source.map(|site| site.name()))
        .values(ids);

    PlanMove {
        modpack: String,
        /// The modpack's own when left out. Say this, the loader or both.
        minecraft_version: Option<String>,
        /// The modpack's own when left out.
        loader: Option<String>,
    } => Words::of("modpack move --plan")
        .option("version", minecraft_version)
        .option("loader", loader)
        .value(modpack);

    CreateModpack {
        name: String,
        /// Such as fabric, neoforge, forge or quilt.
        loader: String,
        /// Such as 1.21.1. The latest release when left out.
        minecraft_version: Option<String>,
    } => Words::of("modpack create")
        .option("loader", Some(loader))
        .option("version", minecraft_version)
        .value(name);

    EditModpack {
        modpack: String,
        new_name: Option<String>,
        /// Only changes what the modpack says. move_modpack gets fitting files too.
        minecraft_version: Option<String>,
        loader: Option<String>,
    } => Words::of("modpack edit")
        .option("rename", new_name)
        .option("version", minecraft_version)
        .option("loader", loader)
        .value(modpack);

    MoveModpack {
        modpack: String,
        /// The modpack's own when left out. Say this, the loader or both.
        minecraft_version: Option<String>,
        /// The modpack's own when left out.
        loader: Option<String>,
        /// What to call the copy.
        new_name: Option<String>,
        /// Leave out the mods without a file for the target. They are in it but
        /// off otherwise.
        leave_out: Option<bool>,
    } => Words::of("modpack move")
        .option("version", minecraft_version)
        .option("loader", loader)
        .option("name", new_name)
        .flag("leave-out", leave_out == Some(true))
        .value(modpack);

    InstallModpack {
        /// The modpack's id, or its slug on Modrinth.
        id: String,
        source: Site,
        /// The version, as project_files lists it. The newest when left out.
        file_id: Option<String>,
        /// What to call it instead of its own name.
        name: Option<String>,
    } => Words::of("modpack install")
        .option("source", Some(source.name()))
        .option("file-id", file_id)
        .option("name", name)
        .value(id);

    ApplyModpack {
        modpack: String,
    } => Words::of("modpack apply").value(modpack);

    GoBack {
        modpack: String,
        /// The number of the change, from modpack_history.
        point: u32,
    } => Words::of("modpack go-back").value(modpack).value(point.to_string());

    DeleteModpack {
        modpack: String,
    } => Words::of("modpack delete --yes").value(modpack);

    Install {
        modpack: String,
        /// Project ids, or slugs on Modrinth. One from another site than
        /// source says so itself, as in curseforge:238222.
        ids: Vec<String>,
        /// The site of the ids that don't say it.
        source: Option<Site>,
        /// A file as project_files lists it, with one id. The newest that
        /// fits when left out.
        file_id: Option<String>,
        /// Don't install the mods it needs along with it. With one id only.
        without_dependencies: Option<bool>,
    } => Words::of("mod install")
        .option("modpack", Some(modpack))
        .option("source", source.map(|site| site.name()))
        .option("file-id", file_id)
        .flag(
            match without_dependencies {
                Some(true) => "without-deps",
                _ => "with-deps",
            },
            true,
        )
        .values(ids);

    Update {
        modpack: String,
        /// Ids of mods in the modpack. All that have an update when left out.
        ids: Option<Vec<String>>,
    } => match ids.filter(|ids| !ids.is_empty()) {
        Some(ids) => Words::of("mod update").value(modpack).values(ids),
        None => Words::of("modpack updates --apply").value(modpack),
    };

    SwitchMods {
        modpack: String,
        /// Ids of mods in the modpack.
        ids: Vec<String>,
        /// Whether the game should load them.
        on: bool,
        /// Also switch what they need to on, or what needs them to off.
        with_related: Option<bool>,
    } => {
        let (command, related) = match on {
            true => ("mod on", "with-deps"),
            false => ("mod off", "with-dependents"),
        };
        Words::of(command)
            .flag(related, with_related == Some(true))
            .value(modpack)
            .values(ids)
    };

    RemoveMods {
        modpack: String,
        /// Ids of mods in the modpack.
        ids: Vec<String>,
        /// Also remove the mods that need them.
        with_dependents: Option<bool>,
    } => Words::of("mod remove")
        .flag("with-dependents", with_dependents == Some(true))
        .value(modpack)
        .values(ids);
}

#[cfg(feature = "launcher")]
commands! {
    ShowInstance {
        /// Its id or name.
        instance: String,
    } => Words::of("instance show").value(instance);

    CreateInstance {
        name: String,
        /// Play this modpack, with its Minecraft version and mod loader.
        modpack: Option<String>,
        /// The latest release when left out. Leave it out with a modpack.
        minecraft_version: Option<String>,
        /// None when left out. Leave it out with a modpack.
        loader: Option<String>,
    } => Words::of("instance create")
        .option("for-modpack", modpack)
        .option("minecraft", minecraft_version)
        .option("loader", loader)
        .value(name);

    PlayInstance {
        /// Its id or name.
        instance: String,
    } => Words::of("instance play --detach").value(instance);

    StopInstance {
        /// Its id or name.
        instance: String,
    } => Words::of("instance stop").value(instance);

    ReadLog {
        /// Its id or name.
        instance: String,
        /// An older log or crash report, as list_logs names it.
        run: Option<String>,
        /// Only errors and their stack traces.
        only_errors: Option<bool>,
        /// Only lines with this text, in any letter case.
        search: Option<String>,
        /// How many lines from the end at most. 200 when left out.
        lines: Option<u32>,
    } => Words::of("instance logs")
        .option("run", run)
        .flag("errors", only_errors == Some(true))
        .option("search", search)
        .option("lines", Some(lines.unwrap_or(200)))
        .value(instance);

    ListLogs {
        /// Its id or name.
        instance: String,
    } => Words::of("instance logs --list").value(instance);

    ExplainCrash {
        /// Its id or name.
        instance: String,
        /// An older log or crash report, as list_logs names it.
        run: Option<String>,
    } => Words::of("instance crash").option("run", run).value(instance);
}

const fn tool<A: Arguments>(
    name: &'static str,
    title: &'static str,
    effect: Effect,
    about: &'static str,
) -> Offered {
    Offered {
        name,
        title,
        about,
        effect,
        feature: None,
        schema: schema::<A>,
        words: words::<A>,
        trim: |_| {},
    }
}

#[cfg(feature = "launcher")]
const fn of_launcher(tool: Offered) -> Offered {
    Offered {
        feature: Some(Feature::Launcher),
        ..tool
    }
}

/// Leaves out the pictures, which are most of a search's answer and say nothing
/// to an assistant, and names the sites as the tools take them.
pub fn without_pictures(result: &mut Value) {
    match result {
        Value::Object(fields) => {
            for picture in ["thumbnailUrls", "modIconUrl", "iconUrl"] {
                fields.remove(picture);
            }
            fields.values_mut().for_each(without_pictures);
        }
        Value::Array(items) => items.iter_mut().for_each(without_pictures),
        Value::String(text) => {
            let site = match text.as_str() {
                "ModSource.modRinth" => "modrinth",
                "ModSource.curseForge" => "curseforge",
                _ => return,
            };
            *text = site.to_string();
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// An entry of a modpack or a file keeps its name, ids and file name. The
/// hashes, the address and the text about the project are most of its room.
pub fn brief_files(result: &mut Value) {
    match result {
        Value::Object(fields) => {
            if let Some(url) = fields.remove("downloadUrl") {
                for long in ["sha1", "sha512", "description", "downloadCount", "license"] {
                    fields.remove(long);
                }
                let name = url.as_str().map(crate::modpack::file_name);
                if let Some(name) = name.filter(|name| !name.is_empty()) {
                    fields.entry("fileName").or_insert(name.into());
                }
            }
            fields.values_mut().for_each(brief_files);
        }
        Value::Array(items) => items.iter_mut().for_each(brief_files),
        _ => {}
    }
}

/// An install of several lists every project in full, of which the names and
/// ids are enough.
fn without_descriptions(plan: &mut Value) {
    match plan {
        Value::Object(fields) => {
            for long in [
                "description",
                "downloadCount",
                "license",
                "authors",
                "dateModified",
            ] {
                fields.remove(long);
            }
            fields.values_mut().for_each(without_descriptions);
        }
        Value::Array(items) => items.iter_mut().for_each(without_descriptions),
        _ => {}
    }
}

/// What going back to each point would change grows with every one, and
/// `point` shows it for the one in question.
fn without_ways_back(history: &mut Value) {
    for change in history.as_array_mut().into_iter().flatten() {
        if let Some(change) = change.as_object_mut() {
            change.remove("goingBack");
        }
    }
}

/// Only what has a newer file, however the user has the list in Quadrant.
fn only_newer(updates: &mut Value) {
    let Some(updates) = updates.as_array_mut() else {
        return;
    };
    updates.retain(|update| !update["newVersion"].is_null());
    for update in updates.iter_mut().filter_map(Value::as_object_mut) {
        // `listed` says which file it is.
        if update.get("listed").is_some_and(|listed| !listed.is_null()) {
            update.remove("newVersion");
        }
        for long in ["description", "downloadCount", "license"] {
            update.remove(long);
        }
    }
}

/// What the commands say for a terminal, said for the tools.
pub fn in_tool_words(tool: &str, text: &str) -> String {
    let related = match tool {
        "remove_mods" => "with_dependents includes it",
        _ => "with_related includes it",
    };
    let words = [
        ("`quadrantmc modpack list`", "list_modpacks"),
        ("`quadrantmc modpack create`", "create_modpack"),
        ("`quadrantmc modpack install`", "install_modpack"),
        ("`quadrantmc instance list`", "list_instances"),
        ("`quadrantmc instance create`", "create_instance"),
        ("`modpack go-back`", "go_back"),
        ("`modpack history ", "modpack_history for `"),
        ("pass --with-dependents to include it", related),
        (
            "pass --with-deps to turn it on too",
            "with_related turns it on too",
        ),
        ("pass --offset", "pass offset"),
        (
            "pass --rename, --version or --loader",
            "pass new_name, minecraft_version or loader",
        ),
        ("pass --version", "edit_modpack sets it"),
        ("pass --loader", "edit_modpack sets it"),
        ("\n\nFor more information, try '--help'.", ""),
    ];
    let said = words
        .iter()
        .fold(text.to_string(), |text, (from, to)| text.replace(from, to));
    said.trim_end().to_string()
}

/// The user's variables and commands around a game can have passwords in them.
#[cfg(feature = "launcher")]
fn without_secrets(instances: &mut Value) {
    const HIDDEN: &str = "(set, not shown)";
    if let Some(instances) = instances.as_array_mut() {
        return instances.iter_mut().for_each(without_secrets);
    }
    let Some(options) = instances.get_mut("options") else {
        return;
    };
    for command in ["wrapper", "preLaunch", "postExit"] {
        if let Some(command) = options.get_mut(command) {
            *command = HIDDEN.into();
        }
    }
    let variables = options.get_mut("env").and_then(Value::as_array_mut);
    for variable in variables.into_iter().flatten() {
        variable["value"] = HIDDEN.into();
    }
}

/// A list of modpacks says how many mods each has, not which.
fn without_mods(modpacks: &mut Value) {
    for modpack in modpacks.as_array_mut().into_iter().flatten() {
        if let Some(mods) = modpack.get_mut("mods") {
            *mods = mods.as_array().map_or(0, Vec::len).into();
        }
        if let Some(modpack) = modpack.as_object_mut() {
            modpack.remove("notes");
        }
    }
}

pub const ALL: &[Offered] = &[
    Offered {
        trim: without_mods,
        ..tool::<ListModpacks>(
            "list_modpacks",
            "List modpacks",
            Effect::Reads,
            "List the user's modpacks with their Minecraft version, mod loader, number of mods and whether they are applied. Start here: other tools take a modpack by its exact name.",
        )
    },
    tool::<ShowModpack>(
        "show_modpack",
        "Show a modpack",
        Effect::Reads,
        "Show one modpack with every mod, resource pack and shader in it, their ids and sources, and the user's notes.",
    ),
    Offered {
        trim: only_newer,
        ..tool::<ModpackUpdates>(
            "check_updates",
            "Check for updates",
            Effect::Reads,
            "List which mods of a modpack have a newer file for its Minecraft version and loader. Installs nothing.",
        )
    },
    Offered {
        trim: without_ways_back,
        ..tool::<ModpackHistory>(
            "modpack_history",
            "Show a modpack's history",
            Effect::Reads,
            "List what was changed in a modpack, the latest first, with the points that go_back takes. With a point, show what going back there would change.",
        )
    },
    tool::<CompareModpacks>(
        "compare_modpacks",
        "Compare modpacks",
        Effect::Reads,
        "Show which mods two modpacks on this computer don't have in common or have in other versions.",
    ),
    tool::<Search>(
        "search_projects",
        "Search Modrinth and CurseForge",
        Effect::Reads,
        "Search Modrinth and CurseForge for mods, resource packs, shaders, data packs and modpacks. Several queries are answered in one call. Pass the modpack it is for to find only what fits.",
    ),
    tool::<ProjectInfo>(
        "project_info",
        "Show projects",
        Effect::Reads,
        "Show what Modrinth or CurseForge says about projects.",
    ),
    tool::<ProjectFiles>(
        "project_files",
        "List projects' files",
        Effect::Reads,
        "List the files of projects, the newest first, with the Minecraft versions and loaders each is for.",
    ),
    tool::<ProjectDependencies>(
        "project_dependencies",
        "List dependencies",
        Effect::Reads,
        "List what the newest files of mods need, go well with and don't work with.",
    ),
    tool::<Changelog>(
        "changelog",
        "Read a changelog",
        Effect::Reads,
        "Read what files of projects change, or everything since the files that a modpack has.",
    ),
    tool::<ModNeeds>(
        "mod_needs",
        "Show what mods need",
        Effect::Reads,
        "Show what mods of a modpack need that is missing or off, and which mods need them. Look here before you turn off or remove a mod.",
    ),
    tool::<MinecraftVersions>(
        "minecraft_versions",
        "List Minecraft versions",
        Effect::Reads,
        "List the Minecraft releases that mods can be for, the newest first.",
    ),
    Offered {
        trim: without_descriptions,
        ..tool::<PlanInstall>(
            "plan_install",
            "Plan an install",
            Effect::Reads,
            "Say what installing mods would bring along, turn on and not work with in a modpack. Installs nothing.",
        )
    },
    tool::<PlanMove>(
        "plan_move",
        "Plan a move",
        Effect::Reads,
        "Say which mods of a modpack have a file for another Minecraft version or loader. Changes nothing and can take a minute.",
    ),
    tool::<CreateModpack>(
        "create_modpack",
        "Create a modpack",
        Effect::Adds,
        "Create an empty modpack.",
    ),
    tool::<InstallModpack>(
        "install_modpack",
        "Install a modpack",
        Effect::Adds,
        "Install a modpack from Modrinth or CurseForge with all its files. One that would replace a modpack of the user's, or has files from elsewhere, is refused: the user has to install it in Quadrant.",
    ),
    tool::<MoveModpack>(
        "move_modpack",
        "Move a modpack",
        Effect::Adds,
        "Make a copy of a modpack for another Minecraft version or loader, with fitting files. The modpack itself stays as it is. See plan_move first.",
    ),
    Offered {
        trim: without_descriptions,
        ..tool::<Install>(
            "install_project",
            "Install into a modpack",
            Effect::Changes,
            "Install mods, resource packs and shaders into a modpack, with the mods they need. Give all of them in one call: it is one change to go back from. One id replaces the file the modpack has of it; of several, what the modpack has already stays.",
        )
    },
    Offered {
        trim: only_newer,
        ..tool::<Update>(
            "update_mods",
            "Update mods",
            Effect::Changes,
            "Update mods of a modpack, or all of them, to the newest files that fit.",
        )
    },
    tool::<SwitchMods>(
        "switch_mods",
        "Turn mods on or off",
        Effect::Changes,
        "Turn mods of a modpack on or off. One that is off stays in the modpack, but the game doesn't load it.",
    ),
    tool::<RemoveMods>(
        "remove_mods",
        "Remove mods",
        Effect::Changes,
        "Remove mods from a modpack. go_back undoes it.",
    ),
    tool::<EditModpack>(
        "edit_modpack",
        "Edit a modpack",
        Effect::Changes,
        "Rename a modpack, or correct which Minecraft version and loader it says it is for. Leaves its files as they are.",
    ),
    tool::<GoBack>(
        "go_back",
        "Undo changes",
        Effect::Changes,
        "Make a modpack what it was before a change, which undoes the later changes too. This can be undone the same way.",
    ),
    tool::<DeleteModpack>(
        "delete_modpack",
        "Delete a modpack",
        Effect::Changes,
        "Delete a modpack with its files. The user can put it back in Quadrant for 30 days. Ask the user first.",
    ),
    tool::<ApplyModpack>(
        "apply_modpack",
        "Apply a modpack",
        Effect::Changes,
        "Make a modpack the one that the user's Minecraft folder loads, in place of the one applied now.",
    ),
    tool::<ClearApplied>(
        "clear_applied_modpack",
        "Apply no modpack",
        Effect::Changes,
        "Have the user's Minecraft folder load no modpack.",
    ),
    #[cfg(feature = "launcher")]
    Offered {
        trim: without_secrets,
        ..of_launcher(tool::<ListInstances>(
            "list_instances",
            "List instances",
            Effect::Reads,
            "List the Minecraft instances that Quadrant plays, and which of them run.",
        ))
    },
    #[cfg(feature = "launcher")]
    Offered {
        trim: without_secrets,
        ..of_launcher(tool::<ShowInstance>(
            "show_instance",
            "Show an instance",
            Effect::Reads,
            "Show one instance and how it starts.",
        ))
    },
    #[cfg(feature = "launcher")]
    of_launcher(tool::<ListLogs>(
        "list_logs",
        "List logs",
        Effect::Reads,
        "List the logs and crash reports of an instance.",
    )),
    #[cfg(feature = "launcher")]
    of_launcher(tool::<ReadLog>(
        "read_log",
        "Read a log",
        Effect::Reads,
        "Read the log of an instance's last game, or of an older one. Sign-ins and the like are taken out.",
    )),
    #[cfg(feature = "launcher")]
    of_launcher(tool::<ExplainCrash>(
        "explain_crash",
        "Explain a crash",
        Effect::Reads,
        "Say why an instance's last game crashed, as far as its log and crash report tell, and what may help. Look here before you read a log.",
    )),
    #[cfg(feature = "launcher")]
    of_launcher(tool::<CreateInstance>(
        "create_instance",
        "Create an instance",
        Effect::Adds,
        "Create a Minecraft instance, for a modpack or without mods.",
    )),
    #[cfg(feature = "launcher")]
    of_launcher(tool::<PlayInstance>(
        "play_instance",
        "Play an instance",
        Effect::Changes,
        "Start the game of an instance on the user's screen, and return once it runs. Downloads what is missing first, which can take minutes. Only when the user asks for it.",
    )),
    #[cfg(feature = "launcher")]
    of_launcher(tool::<StopInstance>(
        "stop_instance",
        "Stop an instance",
        Effect::Changes,
        "End an instance's running game. Only when the user asks for it.",
    )),
];

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    use serde_json::json;

    use super::*;
    use crate::Cli;

    /// Something for every argument that a tool has to get.
    fn filled(schema: &JsonObject, all: bool) -> JsonObject {
        let required = schema.get("required").cloned().unwrap_or(json!([]));
        let properties = schema["properties"].as_object().unwrap();
        let wanted = properties
            .iter()
            .filter(|(name, _)| all || required.as_array().unwrap().contains(&json!(name)));
        let value = |name: &str, about: &Value| {
            let text = about.to_string();
            match name {
                "loader" => json!("fabric"),
                "source" => json!("modrinth"),
                "kind" => json!("shaderpack"),
                _ if text.contains("\"boolean\"") => json!(true),
                _ if text.contains("\"integer\"") => json!(3),
                _ if text.contains("\"array\"") => json!(["--an-id"]),
                _ => json!("--yes"),
            }
        };
        wanted
            .map(|(name, about)| (name.clone(), value(name, about)))
            .collect()
    }

    /// Some options exclude each other, which the command then says itself.
    const EXCLUSIVE: [&str; 1] = ["create_instance"];

    #[test]
    fn every_tool_makes_a_command_out_of_any_text() {
        for tool in ALL {
            let schema = (tool.schema)();
            for all in [false, true] {
                if all && EXCLUSIVE.contains(&tool.name) {
                    continue;
                }
                let mut arguments = filled(&schema, all);
                // Either a version or a loader, which a schema can't say.
                if tool.name.ends_with("_move") || tool.name.starts_with("move_") {
                    arguments.insert("loader".into(), json!("fabric"));
                }
                let words = tool.words(arguments).unwrap();
                let words = std::iter::once("quadrantmc".to_string()).chain(words);
                if let Err(error) = Cli::try_parse_from(words) {
                    panic!("{}: {error}", tool.name);
                }
            }
        }
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn an_instance_is_shown_without_what_may_be_secret() {
        let text = r#"{"env": [{"name": "TOKEN", "value": "s3cret"}], "wrapper": "run s3cret",
            "preLaunch": "s3cret", "postExit": "s3cret"}"#;
        // As the instance's file has it.
        let options: quadrant_core::launcher::options::InstanceOptions =
            serde_json::from_str(text).unwrap();
        let mut shown = json!([{ "name": "A", "options": options }]);
        assert_eq!(shown.to_string().matches("s3cret").count(), 4);
        without_secrets(&mut shown);
        let shown = shown.to_string();
        assert!(
            shown.contains("TOKEN") && !shown.contains("s3cret"),
            "{shown}"
        );
    }

    #[test]
    fn a_site_in_an_answer_can_be_given_to_a_tool() {
        let mut found = json!([{
            "id": "A",
            "source": quadrant_core::models::ModSource::Modrinth,
            "thumbnailUrls": ["https://example.com/a.webp"],
            "twin": { "source": quadrant_core::models::ModSource::CurseForge, "modIconUrl": "" },
        }]);
        without_pictures(&mut found);
        let expected =
            json!([{ "id": "A", "source": "modrinth", "twin": { "source": "curseforge" } }]);
        assert_eq!(found, expected);
    }

    #[test]
    fn every_schema_is_a_plain_object() {
        for tool in ALL {
            let schema = (tool.schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
            assert!(!json!(schema).to_string().contains("$ref"), "{}", tool.name);
        }
    }

    #[test]
    fn what_a_tool_doesnt_know_is_refused() {
        let tool = ALL.iter().find(|it| it.name == "delete_modpack").unwrap();
        let arguments = json!({ "modpack": "A", "pack": "B" });
        let error = tool
            .words(arguments.as_object().unwrap().clone())
            .unwrap_err();
        assert!(error.contains("pack"), "{error}");
    }

    #[test]
    fn an_entry_of_a_modpack_is_short() {
        let mut shown = json!({ "mods": [{ "id": "A", "name": "Sodium", "isOff": true,
            "downloadUrl": "https://example.com/a/sodium%2B1.jar", "sha512": "ff",
            "description": "long", "downloadCount": 5, "license": "MIT" }] });
        brief_files(&mut shown);
        let expected = json!({ "mods": [{ "id": "A", "name": "Sodium", "isOff": true,
            "fileName": "sodium+1.jar" }] });
        assert_eq!(shown, expected);
    }

    #[test]
    fn only_mods_with_an_update_are_listed_as_such() {
        let mut updates = json!([
            { "id": "A", "newVersion": null, "listed": null },
            { "id": "B", "newVersion": { "fileName": "b.jar" }, "listed": { "fileName": "b.jar" },
              "description": "long" },
        ]);
        only_newer(&mut updates);
        assert_eq!(
            updates,
            json!([{ "id": "B", "listed": { "fileName": "b.jar" } }])
        );
    }

    #[test]
    fn a_history_leaves_the_ways_back_to_the_point_asked_for() {
        let mut history = json!([{ "point": 1, "changed": {}, "goingBack": {} }]);
        without_ways_back(&mut history);
        assert_eq!(history, json!([{ "point": 1, "changed": {} }]));
    }

    #[test]
    fn a_hint_names_the_tool_and_its_argument() {
        for (tool, said, meant) in [
            (
                "switch_mods",
                "A needs B; pass --with-dependents to include it.",
                "A needs B; with_related includes it.",
            ),
            (
                "remove_mods",
                "A needs B; pass --with-dependents to include it.",
                "A needs B; with_dependents includes it.",
            ),
            (
                "show_modpack",
                "There is none. `quadrantmc modpack list` shows those there are.",
                "There is none. list_modpacks shows those there are.",
            ),
            (
                "create_modpack",
                "error: invalid value\n\nFor more information, try '--help'.\n",
                "error: invalid value",
            ),
        ] {
            assert_eq!(in_tool_words(tool, said), meant);
        }
    }

    #[test]
    fn a_list_of_modpacks_counts_the_mods() {
        let mut modpacks = json!([{ "name": "A", "mods": [1, 2], "notes": {} }]);
        without_mods(&mut modpacks);
        assert_eq!(modpacks, json!([{ "name": "A", "mods": 2 }]));
    }
}
