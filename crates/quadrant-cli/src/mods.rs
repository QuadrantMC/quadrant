use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand};
use futures::future::join_all;
use quadrant_core::{
    install::{
        FileChoice, ProjectRef,
        plan::{FailedUpdate, InstallPlan, Unavailable, Wish},
    },
    install_defaults::{InstallChoices, InstallDefaults, install_defaults},
    models::{LocalModpack, ModLoader, ModSource, ModType, stated_version},
    providers::{
        self, DependencyKind, FileQuery, Project, ProjectFile, Provider, SearchQuery, SortBy,
    },
    search::{self, MergedCategory, SearchResult},
    settings,
};
use serde::Serialize;

use crate::{
    Ctx, args,
    changelog::{self, ChangelogArgs},
    content::{check_location, note_absent},
    favorites::{self, FavoritesCommand},
    i18n,
    look::{facts, table},
    modpack::{NoModpack, find_modpack},
    output::Report,
    pack_mods::{self, PackModCommand},
    updates::release_mark,
};

#[derive(Debug, Subcommand)]
pub enum ModCommand {
    /// Search the enabled providers.
    Search(SearchArgs),
    /// Show a mod's details.
    Info(ModRef),
    /// List what a mod's file needs, goes well with and doesn't work with.
    Deps(DepsArgs),
    /// List a mod's files, the newest first, for `mod install --file-id`.
    Files(FilesArgs),
    /// List a mod's authors and their profile pages.
    Owners(ModRef),
    /// Install a mod, resource pack or shader pack.
    Install(InstallArgs),
    #[command(flatten)]
    InPack(PackModCommand),
    /// Keep the mods and packs you like, and add them to a modpack.
    #[command(subcommand)]
    Favorites(FavoritesCommand),
    /// Show what a file changes, or everything since the one a modpack has.
    Changelog(ChangelogArgs),
    /// List the categories `mod search --category` accepts.
    Categories {
        /// Only this provider's categories [default: every enabled provider]
        #[arg(long, value_parser = args::source)]
        source: Option<ModSource>,
        /// mod, resourcepack, shaderpack, modpack or datapack
        #[arg(long = "type", value_parser = args::content_type, default_value = "mod")]
        mod_type: ModType,
    },
}

#[derive(Debug, Args)]
pub struct ModRef {
    /// Project id (or Modrinth slug).
    pub id: String,
    /// curseforge (cf) or modrinth (mr)
    #[arg(long, value_parser = args::source)]
    pub source: ModSource,
}

#[derive(Debug, Args)]
pub struct DepsArgs {
    #[command(flatten)]
    mod_: ModRef,
    /// The newest file for this Minecraft version.
    #[arg(long)]
    version: Option<String>,
    /// The newest file for this mod loader.
    #[arg(long, value_parser = args::loader)]
    loader: Option<ModLoader>,
    /// This file [default: the newest one]
    #[arg(long, conflicts_with_all = ["version", "loader"])]
    file_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct FilesArgs {
    #[command(flatten)]
    mod_: ModRef,
    /// Only files for this Minecraft version.
    #[arg(long)]
    version: Option<String>,
    /// Only files for this mod loader.
    #[arg(long, value_parser = args::loader)]
    loader: Option<ModLoader>,
    /// Skip this many files. One call lists up to 50.
    #[arg(long, default_value_t = 0)]
    offset: u32,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    query: Option<String>,
    /// Search only this provider; repeat for both [default: the providers
    /// enabled in settings]
    #[arg(long = "source", value_parser = args::source)]
    sources: Vec<ModSource>,
    /// mod, resourcepack, shaderpack, modpack or datapack
    #[arg(long = "type", value_parser = args::content_type, default_value = "mod")]
    mod_type: ModType,
    /// Minecraft version [default: any, or the --modpack's]
    #[arg(long)]
    version: Option<String>,
    /// Mod loader [default: any, or the --modpack's]
    #[arg(long, value_parser = args::loader)]
    loader: Option<ModLoader>,
    /// Category name or id, see `mod categories`; repeat to match any.
    #[arg(long = "category")]
    categories: Vec<String>,
    /// Only open-source projects (Modrinth only).
    #[arg(long)]
    open_source: bool,
    #[arg(long, value_parser = args::sort_by(), default_value = SortBy::Relevance.value())]
    sort: SortBy,
    /// Skip this many results from each provider.
    #[arg(long, default_value_t = 0)]
    offset: u32,
    #[arg(long, default_value_t = 25)]
    limit: usize,
    /// Search for this modpack: its version and loader become the defaults.
    #[arg(long)]
    modpack: Option<String>,
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    /// Project id (or Modrinth slug).
    pub id: String,
    /// curseforge (cf) or modrinth (mr)
    #[arg(long, value_parser = args::source)]
    pub source: ModSource,
    /// Modpack to install into [default: the last used, the applied or the first
    /// modpack]. Resource packs and shaders only go into one that is named.
    #[arg(long)]
    pub modpack: Option<String>,
    /// Minecraft version [default: the modpack's, or the last used]
    #[arg(long)]
    pub version: Option<String>,
    /// Mod loader [default: the modpack's, or the last used]
    #[arg(long, value_parser = args::loader)]
    pub loader: Option<ModLoader>,
    /// A file to install instead of the newest: a CurseForge file id or a
    /// Modrinth version id
    #[arg(long)]
    pub file_id: Option<String>,
    /// Where a resource pack or shader goes instead, as `content list` names it
    /// [default: the --modpack, or else the Minecraft folder]
    #[arg(long)]
    pub location: Option<String>,
    /// Also install the mods it needs that the modpack doesn't have.
    #[arg(long)]
    pub with_deps: bool,
    /// Say what a mod brings along and doesn't work with, and install nothing.
    #[arg(long)]
    pub dry_run: bool,
}

pub async fn run(command: ModCommand, ctx: &Ctx) -> Result<Report> {
    match command {
        ModCommand::Search(search) => search_mods(ctx, search).await,
        ModCommand::Info(ModRef { id, source }) => {
            let mod_ = source.provider()?.project(&id).await?;
            Report::new(&mod_, describe_mod)
        }
        ModCommand::Deps(asked) => dependencies(asked).await,
        ModCommand::Files(FilesArgs {
            mod_: ModRef { id, source },
            version,
            loader,
            offset,
        }) => {
            let query = FileQuery {
                minecraft: version,
                loader,
                offset,
            };
            let page = source.provider()?.files(&id, query).await?;
            if let Some(next) = page.next {
                ctx.out
                    .note(format!("There may be more; pass --offset {next}."));
            }
            Report::new(&page.files, |files| file_table(files))
        }
        ModCommand::Owners(ModRef { id, source }) => {
            let provider = source.provider()?;
            let owners: Vec<Owner> = provider
                .owners(&id)
                .await?
                .into_iter()
                .map(|username| Owner {
                    url: provider.user_url(&username),
                    username,
                })
                .collect();
            Report::new(&owners, |owners| {
                let rows: Vec<[String; 2]> = owners
                    .iter()
                    .map(|owner| [owner.username.clone(), owner.url.clone()])
                    .collect();
                table(["Name", "Page"], &rows)
            })
        }
        ModCommand::Install(asked) => install(ctx, asked).await,
        ModCommand::InPack(command) => pack_mods::run(command, ctx).await,
        ModCommand::Favorites(command) => favorites::run(command, ctx).await,
        ModCommand::Changelog(asked) => changelog::run(asked, ctx).await,
        ModCommand::Categories { source, mod_type } => {
            let providers = providers(ctx, source.as_slice())?;
            let categories = categories(mod_type, &providers).await?;
            Report::new(&categories, |categories| {
                let rows: Vec<[String; 3]> = categories
                    .iter()
                    .map(|category| {
                        let providers = match category.only_on() {
                            None => "both",
                            Some(provider) => args::source_name(&provider.into()),
                        };
                        [
                            category.header.clone(),
                            category.name.clone(),
                            providers.to_string(),
                        ]
                    })
                    .collect();
                table(["Category", "ID", "From"], &rows)
            })
        }
    }
}

#[derive(Serialize)]
struct Owner {
    username: String,
    url: String,
}

async fn dependencies(asked: DepsArgs) -> Result<Report> {
    let ModRef { id, source } = asked.mod_;
    let query = FileQuery {
        minecraft: asked.version,
        loader: asked.loader,
        offset: 0,
    };
    let provider = source.provider()?;
    let related = provider.related(&id, asked.file_id.as_deref(), query);
    Report::new(&related.await?, |dependencies| {
        if dependencies.is_empty() {
            return "No dependencies.".to_string();
        }
        let rows: Vec<[String; 4]> = dependencies
            .iter()
            .map(|dependency| {
                let kind = match dependency.kind {
                    DependencyKind::Required => "required",
                    DependencyKind::Optional => "optional",
                    DependencyKind::Incompatible => "incompatible",
                };
                [
                    dependency.project.name.clone(),
                    args::source_name(&dependency.project.source).to_string(),
                    dependency.project.id.clone(),
                    kind.to_string(),
                ]
            })
            .collect();
        table(["Name", "From", "ID", "Kind"], &rows)
    })
}

/// What `mod install` did, including the choices it filled in.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Installed {
    id: String,
    name: String,
    source: ModSource,
    mod_type: ModType,
    modpack: Option<String>,
    minecraft_version: String,
    mod_loader: ModLoader,
    /// The mods that came along because others need them.
    dependencies: Vec<String>,
    /// Those that couldn't.
    failed_dependencies: Vec<String>,
}

/// The providers named with `--source`, or else the ones enabled in the
/// settings.
fn providers(ctx: &Ctx, sources: &[ModSource]) -> Result<Vec<Provider>> {
    if !sources.is_empty() {
        return Ok([Provider::CurseForge, Provider::Modrinth]
            .into_iter()
            .filter(|provider| sources.contains(&(*provider).into()))
            .collect());
    }
    let enabled = ctx.host.enabled_providers()?;
    // In request order, whichever is preferred.
    Ok(Provider::available()
        .iter()
        .copied()
        .filter(|provider| enabled.contains(provider))
        .collect())
}

async fn categories(mod_type: ModType, providers: &[Provider]) -> Result<Vec<MergedCategory>> {
    let fetch = |provider: Provider| async move {
        if providers.contains(&provider) {
            provider.categories(mod_type).await
        } else {
            Ok(Vec::new())
        }
    };
    let (curseforge, modrinth) =
        futures::join!(fetch(Provider::CurseForge), fetch(Provider::Modrinth));
    Ok(search::merge_categories(&curseforge?, &modrinth?))
}

/// The Minecraft version to search for, or `None` for any.
fn searched_version(asked: Option<String>, target: Option<&LocalModpack>) -> Option<String> {
    asked
        .or_else(|| target.map(|modpack| modpack.version.clone()))
        .filter(|version| version != "any" && stated_version(version).is_some())
}

async fn search_mods(ctx: &Ctx, search: SearchArgs) -> Result<Report> {
    let providers = providers(ctx, &search.sources)?;
    let target = match &search.modpack {
        Some(name) => Some(find_modpack(&ctx.host, name).await?),
        None => None,
    };
    let is_mod = search.mod_type == ModType::Mod;
    let version = searched_version(search.version, target.as_ref());
    let loader = search
        .loader
        .or_else(|| target.as_ref().map(|modpack| modpack.mod_loader))
        .filter(|_| is_mod);

    let known = if search.categories.is_empty() {
        Vec::new()
    } else {
        categories(search.mod_type, &providers).await?
    };
    let selected = search
        .categories
        .iter()
        .map(|wanted| {
            search::find_category(&known, wanted).ok_or_else(|| {
                anyhow!("unknown category {wanted:?}; `quadrantmc mod categories` lists them")
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let plan = search::plan_providers(&providers, &selected, search.open_source, loader);
    if plan.is_empty() {
        bail!("no provider can run this search; check --source, --open-source and --loader");
    }

    let text = search.query.unwrap_or_default().trim().to_lowercase();
    let requests = plan.into_iter().map(|asked| {
        asked.provider.search(SearchQuery {
            text: text.clone(),
            mod_type: search.mod_type,
            minecraft_version: version.clone(),
            mod_loader: loader,
            categories: asked.categories,
            open_source: search.open_source,
            sort: search.sort,
            offset: search.offset,
        })
    });

    let mut lists = Vec::new();
    let mut first_error = None;
    for result in join_all(requests).await {
        match result {
            Ok(list) => lists.push(list),
            Err(error) => {
                if first_error.is_some() || !lists.is_empty() {
                    ctx.out
                        .warn(format!("A provider failed: {}", i18n::describe(error)));
                } else {
                    first_error = Some(error);
                }
            }
        }
    }
    if lists.is_empty() {
        return Err(first_error.unwrap_or_else(|| anyhow!("no results")));
    }
    if let Some(error) = first_error {
        ctx.out
            .warn(format!("A provider failed: {}", i18n::describe(error)));
    }

    let preferred = ctx.host.enabled_providers()?.into_iter().next();
    let mut results = search::merge_results(&lists, search.sort, preferred);
    results.truncate(search.limit);
    Report::new(&results, |results| {
        if results.is_empty() {
            "No results.".to_string()
        } else {
            result_table(results)
        }
    })
}

pub async fn install(ctx: &Ctx, request: InstallArgs) -> Result<Report> {
    let host = &ctx.host;
    let provider = request.source.provider()?;
    let mod_ = provider.project(&request.id).await?;
    if mod_.mod_type == ModType::Modpack {
        bail!(
            "{} is a modpack; `quadrantmc modpack install` installs it",
            mod_.name
        );
    }
    if matches!(mod_.mod_type, ModType::Unknown | ModType::DataPack) {
        bail!(
            "Quadrant can't install {} projects; only mods, resource packs and shader packs",
            mod_.mod_type.modrinth_name()
        );
    }

    let modpacks = host.get_modpacks(true).await?;
    let versions: Vec<String> = providers::get_versions()
        .await?
        .into_iter()
        .map(|version| version.version)
        .collect();
    let last_used = InstallChoices {
        modpack: host.setting(&settings::LAST_USED_MODPACK)?,
        version: host.setting(&settings::LAST_USED_VERSION)?,
        loader: host
            .setting(&settings::LAST_USED_LOADER)?
            .map(ModLoader::from),
    };
    let asked = InstallChoices {
        modpack: request.modpack.clone(),
        version: request.version.clone(),
        loader: request.loader,
    };
    let InstallDefaults {
        modpack,
        version,
        loader,
    } = install_defaults(mod_.mod_type, &modpacks, &versions, &asked, &last_used);
    if let Some(name) = request
        .modpack
        .as_deref()
        .filter(|_| modpack != request.modpack)
    {
        bail!(NoModpack::new(name, modpacks.iter().map(|it| &it.name)));
    }
    if let Some(location) = &request.location {
        check_location(location)?;
    }
    if version.is_empty() {
        bail!("no Minecraft version to install for; pass --version");
    }
    let is_mod = mod_.mod_type == ModType::Mod;
    if is_mod && modpack.is_none() {
        bail!("mods are installed into a modpack; create one or pass --modpack");
    }
    let modpack = modpack.filter(|_| is_mod || request.location.is_none());
    if request.dry_run && modpack.is_none() {
        bail!("--dry-run says what comes along into a modpack; pass --modpack");
    }

    remember_choices(ctx, &request, &modpacks)?;
    if let Some(modpack) = modpacks
        .iter()
        .find(|pack| Some(&pack.name) == modpack.as_ref())
    {
        warn_if_installed(ctx, &mod_, modpack, request.dry_run);
    }

    let heading = match (&modpack, mod_.mod_type) {
        (Some(modpack), ModType::Mod) => {
            format!("Installing into {modpack} ({version}, {loader}).")
        }
        (Some(modpack), _) => format!("Installing into {modpack} ({version})."),
        (None, _) => format!("Installing for Minecraft {version}."),
    };
    // A dry run installs nothing.
    if !request.dry_run {
        ctx.out.note(heading);
    }
    let project = ProjectRef {
        provider,
        id: mod_.id.clone(),
    };
    let file = match request.file_id {
        Some(file_id) => FileChoice::Exact(file_id),
        None => FileChoice::Newest {
            minecraft: version.clone(),
            loader,
            // `--source` says where from.
            record: None,
        },
    };
    let plan = match &modpack {
        Some(modpack) if (request.with_deps || request.dry_run) => {
            let wishes = [Wish { project, file }];
            if request.dry_run {
                let plan = host.plan_install(modpack, &wishes).await?;
                return Report::new(&plan, describe_plan);
            }
            let _progress = ctx.out.track_progress(host);
            Some(host.install_with_needed(modpack, &wishes).await?)
        }
        _ => {
            let _progress = ctx.out.track_progress(host);
            let location = request.location.as_deref();
            host.install(&project, file, mod_.mod_type, modpack.as_deref(), location)
                .await?;
            None
        }
    };
    if let Some(modpack) = &modpack {
        note_absent(ctx, modpack).await;
    }
    let failure = plan.as_ref().and_then(|plan| explain_installed(ctx, plan));
    let names = |plan: &InstallPlan| {
        plan.came_along()
            .map(|it| it.details.name.clone())
            .collect()
    };

    let installed = Installed {
        id: mod_.id,
        name: mod_.name,
        source: mod_.source,
        mod_type: mod_.mod_type,
        modpack,
        minecraft_version: version,
        mod_loader: loader,
        dependencies: plan.as_ref().map_or_else(Vec::new, names),
        failed_dependencies: plan.map_or_else(Vec::new, |plan| {
            plan.missing.into_iter().map(|it| it.name).collect()
        }),
    };
    Ok(Report::new(&installed, |installed| {
        let target = match &installed.modpack {
            Some(modpack) => format!(" into {modpack}"),
            None => String::new(),
        };
        let mut text = if installed.mod_type == ModType::Mod {
            format!(
                "Installed {}{target} ({}, {}).",
                installed.name, installed.minecraft_version, installed.mod_loader
            )
        } else {
            format!(
                "Installed {}{target} ({}).",
                installed.name, installed.minecraft_version
            )
        };
        if !installed.dependencies.is_empty() {
            text.push_str(&format!(
                "\nDependencies: {}",
                installed.dependencies.join(", ")
            ));
        }
        text
    })?
    .failing_with(failure))
}

/// Picking a modpack, version or loader on the install page stores it for the
/// next install; naming one on the command line does the same.
fn remember_choices(ctx: &Ctx, request: &InstallArgs, modpacks: &[LocalModpack]) -> Result<()> {
    let picked = request
        .modpack
        .as_ref()
        .and_then(|name| modpacks.iter().find(|modpack| &modpack.name == name));
    ctx.host.change_settings(|values| {
        if let Some(picked) = picked {
            settings::LAST_USED_MODPACK.write(values, Some(picked.name.clone()));
        }
        let version = request.version.as_ref();
        if let Some(version) = version.or(picked.map(|picked| &picked.version)) {
            settings::LAST_USED_VERSION.write(values, Some(version.clone()));
        }
        let loader = request.loader;
        if let Some(loader) = loader.or(picked.map(|picked| picked.mod_loader)) {
            settings::LAST_USED_LOADER.write(values, Some(loader.to_string()));
        }
    })
}

fn warn_if_installed(ctx: &Ctx, mod_: &Project, modpack: &LocalModpack, dry_run: bool) {
    let Some(existing) = mod_.installed_in(&modpack.mods) else {
        return;
    };
    if existing.source == mod_.source {
        let again = if dry_run { "" } else { "; installing it again" };
        ctx.out.note(format!(
            "{} is already in {}{again}.",
            mod_.name, modpack.name
        ));
    } else {
        let replaces = if dry_run {
            "installing would replace"
        } else {
            "this replaces"
        };
        ctx.out.note(format!(
            "{} is in {} from {}; {replaces} it with the {} copy.",
            existing.name,
            modpack.name,
            args::source_name(&existing.source),
            args::source_name(&mod_.source)
        ));
    }
}

/// Says what an install did besides what was asked for. Returns the failure to
/// end with when an update or something that is needed couldn't be installed.
pub fn explain_installed(ctx: &Ctx, plan: &InstallPlan) -> Option<anyhow::Error> {
    for line in notes(plan) {
        ctx.out.note(line);
    }
    for missing in &plan.missing {
        ctx.out.warn(missing_text(missing));
    }
    for update in &plan.failed {
        ctx.out.warn(failed_text(update));
    }
    if !plan.failed.is_empty() {
        let names: Vec<_> = plan.failed.iter().map(|it| it.name.as_str()).collect();
        return Some(anyhow!("couldn't update {}", names.join(", ")));
    }
    let missing: Vec<_> = plan.missing.iter().map(|it| it.name.as_str()).collect();
    (!missing.is_empty()).then(|| {
        anyhow!(
            "couldn't install {} of the dependencies: {}",
            missing.len(),
            missing.join(", ")
        )
    })
}

/// What an install brings along, turns on and doesn't work with.
pub fn notes(plan: &InstallPlan) -> Vec<String> {
    let came = plan.came_along().map(|file| {
        let mark = file
            .listed
            .as_ref()
            .map_or("", |listed| release_mark(listed.release_type));
        format!(
            "{}{mark} comes along. {} needs it.",
            file.details.name,
            file.needed_by.join(", ")
        )
    });
    let turned_on = plan.turned_on.iter().map(|it| {
        format!(
            "{} is turned on. {} needs it.",
            it.name,
            it.because_of.join(", ")
        )
    });
    let clashes = plan
        .clashes
        .iter()
        .map(|clash| format!("{} doesn't work with {}.", clash.name, clash.with));
    came.chain(turned_on).chain(clashes).collect()
}

fn missing_text(missing: &Unavailable) -> String {
    format!(
        "Couldn't get {}, which {} needs: {}",
        missing.name,
        missing.needed_by.join(", "),
        i18n::describe(anyhow!(missing.reason.clone()))
    )
}

fn failed_text(update: &FailedUpdate) -> String {
    format!(
        "Couldn't update {}: {}",
        update.name,
        i18n::describe(anyhow!(update.reason.clone()))
    )
}

pub fn describe_plan(plan: &InstallPlan) -> String {
    let files = plan
        .files
        .iter()
        .filter(|file| file.needed_by.is_empty())
        .map(|file| match &file.listed {
            Some(listed) => format!(
                "Installs {}{}.",
                listed.file_name,
                release_mark(listed.release_type)
            ),
            None => format!("Installs {}.", file.details.name),
        });
    let names = |projects: &[Project]| {
        let names: Vec<_> = projects.iter().map(|it| it.name.as_str()).collect();
        names.join(", ")
    };
    let present = (!plan.present.is_empty())
        .then(|| format!("In the modpack already: {}.", names(&plan.present)));
    let optional =
        (!plan.optional.is_empty()).then(|| format!("Optional: {}.", names(&plan.optional)));
    files
        .chain(notes(plan))
        .chain(plan.missing.iter().map(missing_text))
        .chain(present)
        .chain(optional)
        .collect::<Vec<_>>()
        .join("\n")
}

fn result_table(results: &[SearchResult]) -> String {
    let rows: Vec<[String; 5]> = results
        .iter()
        .map(|result| {
            let SearchResult { project, twin } = result;
            [
                project.name.clone(),
                args::source_name(&project.source).to_string(),
                project.id.clone(),
                result.download_count().to_string(),
                twin.as_ref().map_or_else(String::new, |twin| {
                    format!("{} {}", args::source_name(&twin.source), twin.id)
                }),
            ]
        })
        .collect();
    table(["Name", "From", "ID", "Downloads", "Also on"], &rows)
}

fn file_table(files: &[ProjectFile]) -> String {
    if files.is_empty() {
        return "No files.".to_string();
    }
    let rows: Vec<[String; 5]> = files
        .iter()
        .map(|file| {
            let loaders: Vec<_> = file.loaders.iter().map(ToString::to_string).collect();
            [
                file.id.clone(),
                file.file_name.clone() + release_mark(file.release_type),
                file.minecraft_versions.join(", "),
                loaders.join(", "),
                file.published.format("%Y-%m-%d").to_string(),
            ]
        })
        .collect();
    table(
        ["File ID", "File", "Minecraft", "Loaders", "Published"],
        &rows,
    )
}

fn describe_mod(mod_: &Project) -> String {
    let mut rows = vec![
        ["name".to_string(), mod_.name.clone()],
        ["id".to_string(), mod_.id.clone()],
        [
            "source".to_string(),
            args::source_name(&mod_.source).to_string(),
        ],
        [
            "type".to_string(),
            mod_.mod_type.modrinth_name().to_string(),
        ],
        ["downloads".to_string(), mod_.download_count.to_string()],
        ["license".to_string(), mod_.license.clone()],
        ["updated".to_string(), mod_.date_modified.clone()],
        ["url".to_string(), mod_.url.clone()],
    ];
    rows.retain(|[_, value]| !value.is_empty());
    format!("{}\n\n{}", facts(&rows), mod_.description)
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::InstalledMod;

    use super::*;
    use crate::pack_mods::Picked;

    #[tokio::test]
    async fn a_pack_without_a_version_is_searched_for_with_any() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        for (name, version) in [("Bare", "-"), ("Pack", "1.21.1")] {
            let created =
                ctx.host
                    .create_modpack(name.to_string(), version.to_string(), ModLoader::Fabric);
            created.await.unwrap();
        }
        let bare = find_modpack(&ctx.host, "Bare").await.unwrap();
        let pack = find_modpack(&ctx.host, "Pack").await.unwrap();

        assert_eq!(searched_version(None, Some(&bare)), None);
        assert_eq!(
            searched_version(None, Some(&pack)).as_deref(),
            Some("1.21.1")
        );
        assert_eq!(searched_version(Some("any".into()), Some(&pack)), None);
        assert_eq!(
            searched_version(Some("1.20.1".into()), Some(&bare)).as_deref(),
            Some("1.20.1")
        );
    }

    #[tokio::test]
    async fn remove_takes_the_slug_a_mod_was_installed_by() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        for (id, source) in [
            ("394468", ModSource::CurseForge),
            ("AANobbMI", ModSource::Modrinth),
        ] {
            let entry = InstalledMod {
                name: "Sodium".to_string(),
                slug: "sodium".to_string(),
                ..InstalledMod::minimal(
                    id.to_string(),
                    source,
                    "https://cdn.modrinth.com/sodium.jar".to_string(),
                )
            };
            host.register_mod(entry, "Pack".to_string()).await.unwrap();
        }

        let remove = ModCommand::InPack(PackModCommand::Remove {
            picked: Picked {
                modpack: "Pack".to_string(),
                ids: vec!["sodium".to_string()],
            },
            with_dependents: false,
        });
        run(remove, &ctx).await.unwrap();

        let left = find_modpack(host, "Pack").await.unwrap().mods;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "394468");
    }
}
