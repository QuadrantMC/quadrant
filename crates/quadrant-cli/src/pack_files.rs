//! Modpacks as files: importing one, exporting one for other launchers, adding
//! files of this computer, and getting what an imported one misses.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use clap::{Args, ValueEnum};
use quadrant_core::{
    identify::FileKind,
    install::{ProjectRef, modpack::PackImport},
    local_files::{Already, FoundFile, Misfit},
    models::{ModSource, ModType},
    modpacks::export::Extras,
    pack_export::{ExportFormat, ExportOptions, ExportPlan, Way},
    pack_file::{PackFile, missing::MissingFile},
    providers::{FileQuery, newest_release},
};
use quadrant_host::{MadePack, QuadrantHost};
use serde::Serialize;

use crate::{
    Ctx, args,
    content::note_absent,
    i18n,
    look::table,
    modpack::{find_modpack, valid_name},
    output::{Report, confirm},
    pack_server::{note_received, note_shared},
};

/// What an import of a file does beside making the modpack.
#[derive(Debug, Args)]
pub struct FileOptions {
    /// Turn on what the modpack leaves to you.
    #[arg(long)]
    with_optional: bool,
    /// Memory for the instance that plays it, in MB [default: what the modpack
    /// asks for]
    #[cfg(feature = "launcher")]
    #[arg(long, value_name = "MB", hide = true)]
    memory: Option<u64>,
}

impl FileOptions {
    fn memory(&self, pack: &PackFile) -> Option<u64> {
        #[cfg(feature = "launcher")]
        return self.memory.or(pack.memory);
        #[cfg(not(feature = "launcher"))]
        pack.memory
    }
}

#[derive(Debug, Args)]
pub struct InstallPackArgs {
    /// Project id (or Modrinth slug).
    id: String,
    /// curseforge (cf) or modrinth (mr)
    #[arg(long, value_parser = args::source)]
    source: ModSource,
    /// The version to install, as `mod files` lists them [default: the newest
    /// release]
    #[arg(long)]
    file_id: Option<String>,
    /// What to call the modpack [default: its own name]
    #[arg(long)]
    name: Option<String>,
    #[command(flatten)]
    options: FileOptions,
    /// Install it without asking about files that aren't from CurseForge or
    /// Modrinth.
    #[arg(long, short)]
    yes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// A .quadrantExport.zip with every file in it.
    Quadrant,
    /// A .mrpack for Modrinth and most launchers.
    Modrinth,
    /// A .zip for CurseForge.
    Curseforge,
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    pub name: String,
    #[arg(long, value_enum, default_value_t = Format::Quadrant)]
    pub format: Format,
    /// Archive path [default: ./<NAME> with the format's extension]
    #[arg(long, short)]
    pub output: Option<PathBuf>,
    /// Include what is turned off. They stay off in Quadrant's own
    /// format, and are optional in the others.
    #[arg(long)]
    pub with_off: bool,
    /// Leave the name and address of the modpack's server out of Quadrant's own
    /// format, the only one that has them.
    #[arg(long, hide = true)]
    pub without_server: bool,
    /// Overwrite an existing file at the archive path without asking.
    #[arg(long, short)]
    pub yes: bool,
    #[command(flatten)]
    options: OtherFormat,
}

/// What only the formats of other launchers have.
#[derive(Debug, Args)]
#[command(next_help_heading = "With --format modrinth or curseforge")]
struct OtherFormat {
    /// Only list what would be a link and what has to go in as a file.
    #[arg(long)]
    plan: bool,
    /// The version of the modpack itself.
    #[arg(long, value_name = "VERSION", default_value = "1.0.0")]
    pack_version: String,
    /// Leave out the mods' settings.
    #[arg(long)]
    no_settings: bool,
    /// Leave out resource packs and shaders.
    #[arg(long)]
    no_content: bool,
    /// Take copies of files that are published on another site. To publish the
    /// export you need their authors' permission.
    #[arg(long)]
    with_blocked: bool,
}

#[derive(Debug, Args)]
pub struct AddFileArgs {
    modpack: String,
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Only say what the files are and whether they fit.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Debug, Args)]
pub struct MissingArgs {
    modpack: String,
    /// Take a downloaded file for the missing one that it is; repeat for more.
    #[arg(long = "take", value_name = "FILE")]
    files: Vec<PathBuf>,
    /// Take every missing file that is in this folder.
    #[arg(long, value_name = "FOLDER")]
    look: Option<PathBuf>,
    /// Stop asking for the files that are still missing.
    #[arg(long)]
    leave_out: bool,
}

/// `work`, which Ctrl+C gives up and leaves nothing of.
pub async fn until_interrupted<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::select! {
        done = work => done,
        _ = crate::output::interrupted() => bail!("Cancelled."),
    }
}

pub async fn import_file(
    ctx: &Ctx,
    file: &Path,
    name: Option<String>,
    options: &FileOptions,
    yes: bool,
) -> Result<Report> {
    let pack = ctx.host.read_pack_file(std::path::absolute(file)?).await?;
    import(ctx, pack, name, None, options, yes).await
}

pub async fn install(ctx: &Ctx, request: InstallPackArgs) -> Result<Report> {
    let provider = request.source.provider()?;
    let project = provider.project(&request.id).await?;
    if project.mod_type != ModType::Modpack {
        bail!(
            "{} is no modpack; `quadrantmc mod install` installs it",
            project.name
        );
    }
    let file_id = match request.file_id {
        Some(id) => id,
        None => {
            let page = provider.files(&project.id, FileQuery::default()).await?;
            newest_release(page.files.iter())
                .ok_or_else(|| anyhow!("{} has no files", project.name))?
                .id
                .clone()
        }
    };
    let icon = Some(project.mod_icon_url);
    let project = ProjectRef {
        provider,
        id: project.id,
    };
    let pack = {
        let _progress = ctx.out.track_progress(&ctx.host);
        until_interrupted(ctx.host.fetch_pack(&project, &file_id)).await?
    };
    import(ctx, pack, request.name, icon, &request.options, request.yes).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Imported {
    name: String,
    instance: Option<String>,
    missing: Vec<MissingFile>,
    turned_off: Vec<String>,
    left_out: usize,
}

async fn import(
    ctx: &Ctx,
    pack: PackFile,
    name: Option<String>,
    icon: Option<String>,
    options: &FileOptions,
    yes: bool,
) -> Result<Report> {
    let host = &ctx.host;
    let name = match name {
        Some(name) => valid_name(&name)?,
        None => host.free_pack_name(&pack.name)?,
    };
    note_received(ctx, pack.server.as_ref());
    if pack.unlisted > 0 {
        ctx.out.note(format!(
            "This modpack brings {} along that no website is named for.",
            files(pack.unlisted)
        ));
    }
    let sites = pack.other_sites();
    if !sites.is_empty() {
        ctx.out.note(format!(
            "This modpack also downloads files from {}.",
            sites.join(", ")
        ));
    }
    if pack.unlisted > 0 || !sites.is_empty() {
        confirm("Install it anyway?", yes)?;
    }
    let memory = options.memory(&pack);
    let import = PackImport {
        pack,
        name,
        turn_on_optional: options.with_optional,
        icon,
    };
    let made = {
        let _progress = ctx.out.track_progress(host);
        until_interrupted(host.import_modpack(import, memory)).await?
    };
    let MadePack { pack, instance } = made;
    note_absent(ctx, &pack.name).await;
    let imported = Imported {
        name: pack.name,
        instance,
        missing: pack.missing,
        turned_off: pack.turned_off,
        left_out: pack.left_out,
    };
    Report::new(&imported, describe_import)
}

fn describe_import(imported: &Imported) -> String {
    let mut text = format!("Installed {}.", imported.name);
    if let Some(instance) = &imported.instance {
        text.push_str(&format!(" The instance {instance} plays it."));
    }
    if !imported.turned_off.is_empty() {
        text.push_str(&format!(
            "\nTurned off, since the modpack leaves them to you: {}",
            imported.turned_off.join(", ")
        ));
    }
    if imported.left_out > 0 {
        text.push_str(&format!(
            "\nLeft out {}, since settings and unzipped packs go into a game.",
            files(imported.left_out)
        ));
    }
    if !imported.missing.is_empty() {
        text.push_str(&format!(
            "\nYou have to download {} yourself:\n{}\nThen run `quadrantmc modpack missing` with the modpack's name and --look FOLDER.",
            files(imported.missing.len()),
            missing_table(&imported.missing)
        ));
    }
    text
}

fn files(count: usize) -> String {
    match count {
        1 => "1 file".to_string(),
        count => format!("{count} files"),
    }
}

fn missing_table(missing: &[MissingFile]) -> String {
    let rows: Vec<_> = missing
        .iter()
        .map(|file| {
            [
                file.name.clone(),
                file.file_name.clone(),
                file.page
                    .clone()
                    .unwrap_or_else(|| "the modpack doesn't say where from".to_string()),
            ]
        })
        .collect();
    table(["Name", "File", "Page"], &rows)
}

pub async fn missing(ctx: &Ctx, request: MissingArgs) -> Result<Report> {
    let host = &ctx.host;
    let modpack = request.modpack;
    let mut missing = host.missing_files(&modpack).await?;
    let mut taken = Vec::new();
    let mut refused = None;
    for file in request.files {
        let shown = file.display().to_string();
        let key = host
            .take_missing_file(modpack.clone(), missing.clone(), file)
            .await
            .map_err(|error| anyhow!("{shown}: {}", i18n::describe(error)))?;
        missing.retain(|file| file.key != key);
        taken.push(key);
    }
    if let Some(folder) = request.look {
        let looked = host
            .look_for_missing_files(modpack.clone(), missing.clone(), folder)
            .await?;
        missing.retain(|file| !looked.taken.contains(&file.key));
        taken.extend(looked.taken);
        refused = looked.refused;
    }
    // What was refused is there, so nobody gives it up yet.
    if request.leave_out && refused.is_none() {
        let keys: Vec<_> = missing.iter().map(|file| file.key.clone()).collect();
        host.leave_out_missing_files(&modpack, &keys)?;
        missing.clear();
    }
    if !taken.is_empty() {
        note_absent(ctx, &modpack).await;
    }
    let still = Still { taken, missing };
    Report::new(&still, |still| {
        let mut lines = Vec::new();
        if !still.taken.is_empty() {
            lines.push(format!("Added {}.", files(still.taken.len())));
        }
        lines.push(if still.missing.is_empty() {
            "Nothing is missing.".to_string()
        } else {
            missing_table(&still.missing)
        });
        lines.join("\n")
    })
    .map(|report| report.failing_with(refused))
}

/// What `modpack missing` prints.
#[derive(Serialize)]
struct Still {
    taken: Vec<String>,
    missing: Vec<MissingFile>,
}

pub async fn export(ctx: &Ctx, request: ExportArgs) -> Result<Report> {
    let ExportArgs {
        name,
        format,
        output,
        with_off,
        without_server,
        yes,
        options,
    } = request;
    let host = &ctx.host;
    find_modpack(host, &name).await?;
    let format = match format {
        Format::Quadrant => None,
        Format::Modrinth => Some(ExportFormat::Modrinth),
        Format::Curseforge => Some(ExportFormat::CurseForge),
    };
    let plan = match format {
        Some(format) => Some(until_interrupted(host.plan_export(&name, format)).await?),
        None if options.plan => bail!("--plan needs --format modrinth or curseforge"),
        None => None,
    };
    if let Some(plan) = plan.as_ref().filter(|_| options.plan) {
        return Report::new(plan, describe_plan);
    }

    let extension = format.map_or("quadrantExport.zip", ExportFormat::extension);
    let output = output.unwrap_or_else(|| PathBuf::from(format!("{name}.{extension}")));
    let destination = destination(output, yes)?;
    let _progress = ctx.out.track_progress(host);
    let mut left_out = Vec::new();
    match plan {
        None => {
            let extras = Extras {
                off: with_off,
                server: !without_server,
            };
            if extras.server {
                note_shared(ctx, &name).await?;
            }
            host.export_modpack_with(name, destination.clone(), extras)
                .await?;
        }
        Some(plan) => {
            let options = ExportOptions {
                name,
                version: options.pack_version,
                with_settings: !options.no_settings,
                with_content: !options.no_content,
                with_off,
                with_blocked: options.with_blocked,
            };
            let kept_back = plan.files.iter().filter(|file| options.keeps_back(file));
            left_out.extend(kept_back.map(|file| file.file_name.clone()));
            let work = host.write_export(plan, options, destination.clone());
            until_interrupted(work).await?;
        }
    }
    if !left_out.is_empty() {
        ctx.out.warn(format!(
            "Left out, since they are only published on the other site: {}. --with-blocked takes copies of them.",
            left_out.join(", ")
        ));
    }
    Report::new(&destination, |destination| {
        format!("Exported to {}", destination.display())
    })
}

fn destination(output: PathBuf, yes: bool) -> Result<PathBuf> {
    let destination = std::path::absolute(output)?;
    if destination.exists() {
        confirm(
            &format!("{} already exists. Overwrite it?", destination.display()),
            yes,
        )?;
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(destination)
}

fn describe_plan(plan: &ExportPlan) -> String {
    let rows: Vec<_> = plan
        .files
        .iter()
        .map(|file| {
            let way = match file.way {
                Way::Link => "a link",
                Way::Inside => "goes in as a file",
                Way::Blocked => "only on the other site, left out without --with-blocked",
            };
            let off = if file.is_on {
                ""
            } else {
                ", turned off, left out without --with-off"
            };
            [
                file.name.clone(),
                file.file_name.clone(),
                format!("{way}{off}"),
            ]
        })
        .collect();
    let mut text = format!(
        "{}  {}  {}",
        plan.modpack,
        plan.minecraft_version,
        match &plan.loader_version {
            Some(version) => format!("{} {version}", plan.mod_loader),
            None => plan.mod_loader.to_string(),
        }
    );
    if !rows.is_empty() {
        text.push_str(&format!("\n\n{}", table(["Name", "File", "Way"], &rows)));
    }
    if plan.settings > 0 {
        text.push_str(&format!("\n\n{} with settings", files(plan.settings)));
    }
    text
}

/// A file as `modpack add-file` prints it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileReport {
    path: PathBuf,
    kind: FileKind,
    name: String,
    version: Option<String>,
    /// Where the file is published. `None` for one only this computer has.
    source: Option<ModSource>,
    /// Why it most likely won't run.
    misfit: Option<String>,
    is_already_there: bool,
    /// What it is called in the modpack, once it was added.
    added_as: Option<String>,
    #[serde(skip)]
    says: String,
}

pub async fn add_file(ctx: &Ctx, request: AddFileArgs) -> Result<Report> {
    let host = &ctx.host;
    let AddFileArgs {
        modpack,
        files,
        dry_run,
    } = request;
    find_modpack(host, &modpack).await?;
    let paths = files
        .into_iter()
        .map(|file| {
            if !file.exists() {
                bail!("there is no {}", file.display());
            }
            Ok(std::path::absolute(file)?)
        })
        .collect::<Result<Vec<_>>>()?;
    let found = until_interrupted(host.look_at_files(paths, Some(&modpack), None)).await?;
    let mut reports: Vec<_> = found.iter().map(report).collect();
    let mut failed = 0;
    if !dry_run {
        failed += add(host, &modpack, found, &mut reports).await?;
        note_absent(ctx, &modpack).await;
    }
    let failure = (failed > 0).then(|| anyhow!("couldn't add {}", self::files(failed)));
    Ok(Report::new(&reports, |reports| {
        let rows: Vec<_> = reports
            .iter()
            .map(|file| {
                let version = file.version.as_deref().unwrap_or_default();
                [
                    format!("{} {version}", file.name).trim_end().to_string(),
                    kind_name(file.kind).to_string(),
                    file.says.clone(),
                ]
            })
            .collect();
        table(["Name", "Kind", "State"], &rows)
    })?
    .failing_with(failure))
}

/// Adds those of `found` that a modpack can have and notes in `reports` what
/// came of it. Returns how many it couldn't add.
async fn add(
    host: &QuadrantHost,
    modpack: &str,
    found: Vec<FoundFile>,
    reports: &mut [FileReport],
) -> Result<usize> {
    let mut failed = found.iter().filter(|file| !file.can_be_added()).count();
    let wanted = |file: &FoundFile| file.can_be_added() && file.already != Some(Already::Same);
    let (indexes, wanted): (Vec<_>, Vec<_>) = found
        .into_iter()
        .enumerate()
        .filter(|(_, file)| wanted(file))
        .unzip();
    let added = host.add_files(wanted, Some(modpack), None).await?;
    for (index, added) in indexes.into_iter().zip(added) {
        let report = &mut reports[index];
        match added.result {
            Ok(added) => {
                let how = if added.is_listed {
                    "added"
                } else {
                    "added, only on this computer"
                };
                report.says = match &report.misfit {
                    Some(misfit) => format!("{how}, but it is {misfit}"),
                    None => how.to_string(),
                };
                report.added_as = Some(added.file_name);
            }
            Err(error) => {
                failed += 1;
                report.says = i18n::describe(error);
            }
        }
    }
    Ok(failed)
}

fn report(file: &FoundFile) -> FileReport {
    let misfit = file.misfit.as_ref().map(|misfit| match misfit {
        Misfit::Loader(loaders) => {
            let loaders: Vec<_> = loaders.iter().map(ToString::to_string).collect();
            format!("for {}", loaders.join(", "))
        }
        Misfit::Minecraft(versions) => format!("for Minecraft {versions}"),
    });
    let mut says = Vec::new();
    match &file.already {
        Some(Already::Same) => says.push("already there".to_string()),
        Some(Already::OtherVersion(name)) if file.known.is_some() => {
            says.push(format!("replaces {name}"));
        }
        Some(Already::OtherVersion(name)) => says.push(format!("beside {name}")),
        Some(Already::SameName) => says.push("another file has its name".to_string()),
        None => {}
    }
    says.extend(misfit.clone());
    says.push(match (&file.known, file.kind) {
        _ if file.kind.is_modpack() => "`quadrantmc modpack import` takes it".to_string(),
        (_, FileKind::PrismInstance) if cfg!(feature = "launcher") => {
            "`quadrantmc instance import` takes it".to_string()
        }
        _ if !file.can_be_added() => "can't be added to a modpack".to_string(),
        (Some(entry), _) => format!("published on {}", args::source_name(&entry.source)),
        (None, _) => "only on this computer".to_string(),
    });
    FileReport {
        path: file.path.clone(),
        kind: file.kind,
        name: file.name.clone(),
        version: file.version.clone(),
        source: file.known.as_ref().map(|entry| entry.source.clone()),
        misfit,
        is_already_there: file.already == Some(Already::Same),
        added_as: None,
        says: says.join(", "),
    }
}

fn kind_name(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Mod => "mod",
        FileKind::ResourcePack => "resource pack",
        FileKind::ShaderPack => "shader",
        FileKind::DataPack => "data pack",
        FileKind::World => "world",
        FileKind::ModrinthPack => "Modrinth modpack",
        FileKind::CurseForgePack => "CurseForge modpack",
        FileKind::QuadrantPack => "Quadrant modpack",
        FileKind::PrismInstance => "Prism instance",
        FileKind::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modpack::{ModpackCommand, run};
    use quadrant_core::models::ModLoader;

    async fn ctx_with_pack(dir: &Path) -> Ctx {
        let ctx = Ctx::in_dir(dir);
        ctx.host
            .create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        ctx
    }

    fn json(report: &Report) -> serde_json::Value {
        serde_json::from_str(&report.rendered(true).unwrap().unwrap()).unwrap()
    }

    /// Nothing in it asks a provider, since the packs have no mods.
    #[tokio::test]
    async fn a_file_is_imported_under_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_with_pack(dir.path()).await;
        let file = dir.path().join("pack.zip");
        let export = ModpackCommand::Export(ExportArgs {
            name: "Pack".to_string(),
            format: Format::Quadrant,
            output: Some(file.clone()),
            with_off: false,
            without_server: false,
            yes: false,
            options: OtherFormat {
                plan: false,
                pack_version: "1".to_string(),
                no_settings: false,
                no_content: false,
                with_blocked: false,
            },
        });
        run(export, &ctx).await.unwrap();

        let import = ModpackCommand::Import {
            code: file.display().to_string(),
            name: None,
            options: FileOptions {
                with_optional: false,
                #[cfg(feature = "launcher")]
                memory: None,
            },
            yes: false,
        };
        let report = run(import, &ctx).await.unwrap();
        assert_eq!(json(&report)["name"], "Pack 2");
        let instance = cfg!(feature = "launcher").then_some("Pack-2");
        assert_eq!(json(&report)["instance"], serde_json::json!(instance));
        let made = find_modpack(&ctx.host, "Pack 2").await.unwrap();
        assert_eq!(
            (made.version.as_str(), made.mod_loader),
            ("1.21.1", ModLoader::Fabric)
        );
    }

    #[tokio::test]
    async fn files_a_modpack_cant_have_fail_the_command_and_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_with_pack(dir.path()).await;
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "text").unwrap();
        let request = AddFileArgs {
            modpack: "Pack".to_string(),
            files: vec![file],
            dry_run: false,
        };
        let report = add_file(&ctx, request).await.unwrap();
        assert_eq!(
            report.rendered(false).unwrap().unwrap(),
            "notes.txt\tunknown\tcan't be added to a modpack"
        );
        assert!(ctx.out.print(report).is_err());
    }

    /// What isn't a modpack's own has no game to go to.
    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn what_was_taken_is_told_when_another_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_with_pack(dir.path()).await;
        ctx.host
            .set_config_value("launcherOnly", true.into())
            .unwrap();
        let missing = |path: &str, sha1: &str| {
            serde_json::json!({
                "from": "elsewhere", "path": path, "size": 1, "isOptional": false, "sha1": sha1,
            })
        };
        let missing = serde_json::json!([
            missing("config/a.zip", "86f7e437faa5a7fce15d1ddcb9eaeaea377667b8"),
            missing("mods/b.jar", "e9d71f5ee7c92d6dc9e92ffdad17b8bd49418f98"),
        ]);
        let pack = ctx
            .host
            .get_minecraft_folder()
            .unwrap()
            .join("modpacks/Pack");
        std::fs::write(pack.join(".quadrantMissing.json"), missing.to_string()).unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        std::fs::write(downloads.join("a.zip"), "a").unwrap();
        std::fs::write(downloads.join("b.jar"), "b").unwrap();

        let request = MissingArgs {
            modpack: "Pack".to_string(),
            files: Vec::new(),
            look: Some(downloads),
            leave_out: true,
        };
        let report = super::missing(&ctx, request).await.unwrap();
        assert_eq!(json(&report)["taken"], serde_json::json!(["mods/b.jar"]));
        assert!(ctx.out.print(report).is_err());
        assert_eq!(ctx.host.count_missing_files("Pack").unwrap(), 1);
    }

    #[test]
    fn an_import_says_what_is_left_to_do() {
        let imported = Imported {
            name: "Big pack".to_string(),
            instance: Some("Big-pack".to_string()),
            missing: Vec::new(),
            turned_off: vec!["Minimap".to_string()],
            left_out: 1,
        };
        assert_eq!(
            describe_import(&imported),
            "Installed Big pack. The instance Big-pack plays it.\n\
             Turned off, since the modpack leaves them to you: Minimap\n\
             Left out 1 file, since settings and unzipped packs go into a game."
        );
    }
}
