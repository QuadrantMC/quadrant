use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use futures::future::join_all;
use quadrant_core::{
    error::ErrorCode,
    install::{FileChoice, ProjectRef, modpack::Replaced},
    links::{parse_share_code, share_link},
    models::{InstalledMod, LocalModpack, ModLoader, ModSource, UniversalModFile},
    modpacks::{listing_order, review::review_incoming_mods},
    pack_dir::clean_name,
    providers::{Project, UpdateCheck, check_update, get_versions},
    settings,
};
use quadrant_host::QuadrantHost;
use serde::Serialize;

use crate::{
    Ctx, args,
    deleted::way_back,
    output::{Report, confirm, date, table},
};

const WINDOWS_APPLY_HELP: &str =
    "https://github.com/QuadrantMC/quadrant/wiki/Fixing-Windows-issues";

#[derive(Debug, Subcommand)]
pub enum ModpackCommand {
    /// List modpacks, the applied one first, then the most recently synced.
    List {
        /// Only modpacks whose name, version or loader contains this text.
        #[arg(long)]
        query: Option<String>,
        /// Include the empty "free" modpack that `modpack clear` applies.
        #[arg(long)]
        include_free: bool,
    },
    /// Show a modpack and its mods.
    Show {
        name: String,
        /// List the mods as the modpack file records them, without asking the
        /// providers for details.
        #[arg(long)]
        no_details: bool,
    },
    /// Create an empty modpack.
    Create {
        name: String,
        /// Minecraft version [default: the latest release]
        #[arg(long)]
        version: Option<String>,
        /// Mod loader, such as fabric, forge, neoforge or quilt.
        #[arg(long, value_parser = args::loader)]
        loader: ModLoader,
    },
    /// Rename a modpack or change its Minecraft version or loader.
    Edit {
        name: String,
        #[arg(long, value_name = "NAME")]
        rename: Option<String>,
        #[arg(long)]
        version: Option<String>,
        #[arg(long, value_parser = args::loader)]
        loader: Option<ModLoader>,
    },
    /// Delete a modpack and its files.
    Delete {
        name: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Make a modpack the one Minecraft loads.
    Apply { name: String },
    /// Apply an empty modpack so Minecraft loads no mods.
    Clear,
    /// Export a modpack as a .quadrantExport.zip archive.
    Export {
        name: String,
        /// Archive path [default: ./<NAME>.quadrantExport.zip]
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Overwrite an existing file at the archive path without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// List mods with a newer file for the modpack's version and loader.
    Updates {
        name: String,
        /// Install every available update.
        #[arg(long)]
        apply: bool,
    },
    /// Match files the modpack doesn't track to mods on the providers.
    Identify { name: String },
    /// Record an identified file as a mod of the modpack.
    Register {
        name: String,
        #[arg(long)]
        id: String,
        /// curseforge (cf) or modrinth (mr)
        #[arg(long, value_parser = args::source)]
        source: ModSource,
        #[arg(long)]
        download_url: String,
    },
    /// Share a modpack through Quadrant Share and print its link.
    Share { name: String },
    /// Install a modpack from a Quadrant Share code or link.
    Import {
        /// A 7-digit code or a https://usequadrant.dev/modpack/<code> link.
        code: String,
        /// Install under a different name.
        #[arg(long)]
        name: Option<String>,
        /// Replace a local modpack with the same name without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Print the modpacks folder.
    Folder {
        /// Open it in the file manager.
        #[arg(long)]
        open: bool,
    },
}

pub async fn run(command: ModpackCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        ModpackCommand::List {
            query,
            include_free,
        } => {
            let mut modpacks = host.get_modpacks(!include_free).await?;
            modpacks.sort_by(listing_order);
            if let Some(query) = query {
                modpacks.retain(|modpack| modpack.matches(&query));
            }
            Report::new(&modpacks, |modpacks| {
                let rows: Vec<[String; 5]> = modpacks
                    .iter()
                    .map(|modpack| {
                        [
                            modpack.name.clone(),
                            modpack.version.clone(),
                            modpack.mod_loader.to_string(),
                            mod_count(modpack.mods.len()),
                            modpack_flags(modpack),
                        ]
                    })
                    .collect();
                table(&rows)
            })
        }
        ModpackCommand::Show { name, no_details } => {
            let modpack = find_modpack(host, &name).await?;
            if no_details {
                return Report::new(&modpack, |modpack| {
                    describe_modpack(modpack, &installed_rows(&modpack.mods))
                });
            }
            let lookups = join_all(modpack.mods.iter().map(project_of)).await;
            let (found, _) = answered(ctx, &modpack, |label| format!("look up {label}"), lookups);
            let mut mods: Vec<Project> = found.into_iter().map(|(_, project)| project).collect();
            mods.sort_by_key(|mod_| std::cmp::Reverse(mod_.download_count));
            let shown = ModpackWithMods { modpack, mods };
            Report::new(&shown, |shown| {
                let rows = shown
                    .mods
                    .iter()
                    .map(|mod_| {
                        [
                            mod_.name.clone(),
                            mod_.id.clone(),
                            args::source_name(&mod_.source).to_string(),
                            installed_file(&shown.modpack, &mod_.id),
                        ]
                    })
                    .collect::<Vec<_>>();
                describe_modpack(&shown.modpack, &rows)
            })
        }
        ModpackCommand::Create {
            name,
            version,
            loader,
        } => {
            let name = valid_name(&name)?;
            let version = match version {
                Some(version) => version,
                None => latest_version().await?,
            };
            host.create_modpack(name.clone(), version.clone(), loader)
                .await?;
            Ok(Report::message(format!(
                "Created {name} ({version}, {loader})."
            )))
        }
        ModpackCommand::Edit {
            name,
            rename,
            version,
            loader,
        } => {
            if rename.is_none() && version.is_none() && loader.is_none() {
                bail!("nothing to change; pass --rename, --version or --loader");
            }
            let rename = rename.as_deref().map(valid_name).transpose()?;
            let new_name = rename.clone().unwrap_or_else(|| name.clone());
            host.update_modpack(name, rename, version, loader).await?;
            Ok(Report::message(format!("Updated {new_name}.")))
        }
        ModpackCommand::Delete { name, yes } => {
            find_modpack(host, &name).await?;
            confirm(&format!("Delete the modpack {name} and its mods?"), yes)?;
            let deleted = host.move_modpack_to_deleted(&name)?;
            Report::new(&deleted, |deleted| {
                format!("Deleted {name}. {}", way_back(deleted))
            })
        }
        ModpackCommand::Apply { name } => {
            if find_modpack(host, &name).await?.is_applied {
                return Ok(Report::message(format!("{name} is already applied.")));
            }
            explain_apply(ctx, host.frontend_apply_modpack(name.clone()))?;
            Ok(Report::message(format!("Applied {name}.")))
        }
        ModpackCommand::Clear => {
            explain_apply(ctx, host.clear_applied_modpack().await)?;
            Ok(Report::message("Cleared the mods folder."))
        }
        ModpackCommand::Export { name, output, yes } => {
            find_modpack(host, &name).await?;
            let destination = std::path::absolute(
                output.unwrap_or_else(|| PathBuf::from(format!("{name}.quadrantExport.zip"))),
            )?;
            if destination.exists() {
                confirm(
                    &format!("{} already exists. Overwrite it?", destination.display()),
                    yes,
                )?;
            }
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let _progress = ctx.out.track_progress(host);
            host.export_modpack_to(name, destination.clone()).await?;
            Report::new(&destination, |destination| {
                format!("Exported to {}", destination.display())
            })
        }
        ModpackCommand::Updates { name, apply } => updates(ctx, &name, apply).await,
        ModpackCommand::Identify { name } => identify(ctx, &name).await,
        ModpackCommand::Register {
            name,
            id,
            source,
            download_url,
        } => {
            host.register_mod(
                InstalledMod::minimal(id.clone(), source, download_url),
                name.clone(),
            )
            .await?;
            Ok(Report::message(format!("Registered {id} in {name}.")))
        }
        ModpackCommand::Share { name } => {
            ctx.require_account_build()?;
            ctx.require_api_key()?;
            let response = host.share_modpack(name).await?;
            let shared = Shared {
                url: share_link(response.code),
                code: response.code,
                uses_left: response.uses_left,
            };
            Report::new(&shared, |shared| {
                format!("{}\n{} uses left", shared.url, shared.uses_left)
            })
        }
        ModpackCommand::Import { code, name, yes } => import(ctx, &code, name, yes).await,
        ModpackCommand::Folder { open } => {
            let folder = host.get_modpacks_folder()?;
            if open {
                std::fs::create_dir_all(&folder)?;
                open::that_detached(&folder)?;
            }
            Report::new(&folder, |folder| folder.display().to_string())
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModpackWithMods {
    modpack: LocalModpack,
    mods: Vec<Project>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shared {
    url: String,
    code: i32,
    uses_left: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IdentifiedFile {
    file_name: String,
    candidates: Vec<Candidate>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    id: String,
    source: ModSource,
    download_url: String,
    name: Option<String>,
}

pub async fn find_modpack(host: &QuadrantHost, name: &str) -> Result<LocalModpack> {
    host.get_modpacks(false)
        .await?
        .into_iter()
        .find(|modpack| modpack.name == name)
        .ok_or_else(|| ErrorCode::ModpackMissing.into())
}

async fn latest_version() -> Result<String> {
    get_versions()
        .await?
        .into_iter()
        .next()
        .map(|version| version.version)
        .ok_or_else(|| anyhow!("no Minecraft versions are available"))
}

fn explain_apply(ctx: &Ctx, result: Result<()>) -> Result<()> {
    if result.is_err() && cfg!(target_os = "windows") {
        ctx.out.note(format!(
            "If applying keeps failing, see {WINDOWS_APPLY_HELP}"
        ));
    }
    result
}

/// An entry of a modpack as its provider knows it, under the id the modpack has
/// it by. Nobody knows more about a link or an upload than the entry itself.
pub async fn project_of(entry: &InstalledMod) -> Result<Project> {
    if entry.source.site().is_none() {
        return Ok(entry.into());
    }
    let project = entry.source.provider()?.project(&entry.id).await?;
    Ok(Project {
        id: entry.id.clone(),
        ..project
    })
}

/// What was learned about each mod of the modpack, in its order. Names the mods
/// whose lookup failed on stderr, and returns their labels too. `attempt` says
/// what was tried for the mod with a label.
fn answered<'a, T>(
    ctx: &Ctx,
    modpack: &'a LocalModpack,
    attempt: fn(&str) -> String,
    answers: Vec<Result<T>>,
) -> (Vec<(&'a InstalledMod, T)>, Vec<String>) {
    let mut found = Vec::new();
    let mut failed = Vec::new();
    for (entry, answer) in modpack.mods.iter().zip(answers) {
        match answer {
            Ok(answer) => found.push((entry, answer)),
            Err(error) => {
                let label = format!("{} ({})", entry.name, entry.id);
                ctx.out.warn(format!(
                    "Couldn't {}: {}",
                    attempt(&label),
                    crate::i18n::describe(error)
                ));
                failed.push(label);
            }
        }
    }
    (found, failed)
}

/// A mod and the file it can be updated to.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    #[serde(flatten)]
    pub project: Project,
    pub new_version: Option<UniversalModFile>,
}

async fn updates(ctx: &Ctx, name: &str, apply: bool) -> Result<Report> {
    let host = &ctx.host;
    let modpack = find_modpack(host, name).await?;
    let show_unupgradeable = host.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;
    let checks = modpack.mods.iter().map(async |entry| {
        let check = match entry.source.site() {
            Some(_) => {
                Some(check_update(entry, modpack.version.clone(), modpack.mod_loader).await?)
            }
            None => None,
        };
        Ok((project_of(entry).await?, check))
    });
    let (checked, failed) = answered(
        ctx,
        &modpack,
        |label| format!("check {label} for updates"),
        join_all(checks).await,
    );

    let mut updates = Vec::new();
    let mut rows = Vec::new();
    for (entry, (project, check)) in checked {
        let (new_version, says) = match check {
            Some(UpdateCheck::Available(file)) => {
                let says = if apply {
                    format!("updated to {}", file.file_name)
                } else {
                    format!("-> {}", file.file_name)
                };
                (Some(file), says)
            }
            Some(_) if !show_unupgradeable => continue,
            Some(UpdateCheck::UpToDate) => (None, "up to date".to_string()),
            Some(UpdateCheck::Barred) => (None, "its author bars other apps".to_string()),
            None if entry.source == ModSource::Quadrant => (None, "an uploaded file".to_string()),
            None => (None, "a link".to_string()),
        };
        rows.push([project.name.clone(), file_name(&entry.download_url), says]);
        updates.push(Update {
            project,
            new_version,
        });
    }

    if apply {
        let _progress = ctx.out.track_progress(host);
        for update in &updates {
            let Some(file) = update.new_version.clone() else {
                continue;
            };
            install_update(host, &update.project, file, &modpack.name).await?;
        }
    }

    let failure = (!failed.is_empty()).then(|| {
        anyhow!(
            "couldn't check {}: {}",
            mod_count(failed.len()),
            failed.join(", ")
        )
    });
    let some_failed = failure.is_some();
    Ok(Report::new(&updates, |_| {
        if !rows.is_empty() {
            table(&rows)
        } else if some_failed {
            "No updates for the mods that could be checked.".to_string()
        } else {
            "Every mod is up to date.".to_string()
        }
    })?
    .failing_with(failure))
}

/// Installs the newer `file` an update check found for a mod of `modpack`.
pub async fn install_update(
    host: &QuadrantHost,
    project: &Project,
    file: UniversalModFile,
    modpack: &str,
) -> Result<()> {
    let id = project.id.clone();
    let provider = project.source.provider()?;
    host.install(
        &ProjectRef { provider, id },
        FileChoice::Resolved(file),
        project.mod_type,
        Some(modpack),
        None,
    )
    .await
}

async fn identify(ctx: &Ctx, name: &str) -> Result<Report> {
    let host = &ctx.host;
    find_modpack(host, name).await?;
    let mut by_file: BTreeMap<String, Vec<InstalledMod>> = BTreeMap::new();
    for identified in host.identify_modpack(name.to_string()).await? {
        by_file
            .entry(identified.file_name)
            .or_default()
            .push(identified.installed_mod);
    }

    let mut files = Vec::new();
    for (file_name, installed) in by_file {
        let candidates = installed
            .iter()
            .zip(join_all(installed.iter().map(project_of)).await)
            .map(|(candidate, details)| Candidate {
                id: candidate.id.clone(),
                source: candidate.source.clone(),
                download_url: candidate.download_url.clone(),
                name: details.ok().map(|details| details.name),
            })
            .collect();
        files.push(IdentifiedFile {
            file_name,
            candidates,
        });
    }

    Report::new(&files, |files| {
        if files.is_empty() {
            return "No files could be identified.".to_string();
        }
        files
            .iter()
            .map(|file| {
                let candidates = file
                    .candidates
                    .iter()
                    .map(|candidate| {
                        format!(
                            "  {} ({} {})\n    quadrantmc modpack register {} --id {} --source {} --download-url {}",
                            candidate.name.as_deref().unwrap_or("unknown mod"),
                            args::source_name(&candidate.source),
                            candidate.id,
                            shell_quote(name),
                            shell_quote(&candidate.id),
                            args::source_name(&candidate.source),
                            shell_quote(&candidate.download_url)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("{}\n{candidates}", file.file_name)
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    })
}

pub async fn import(ctx: &Ctx, code: &str, name: Option<String>, yes: bool) -> Result<Report> {
    let code = parse_share_code(code).ok_or_else(|| {
        anyhow!(
            "expected a 7-digit share code or a {} link",
            share_link("<code>")
        )
    })?;
    ctx.require_api_key()?;
    let mut modpack = ctx.host.account().get_quadrant_share_modpack(&code).await?;
    if let Some(name) = name {
        modpack.name = valid_name(&name)?;
    }
    let installed = modpack.name.clone();
    confirm_unverifiable_files(ctx, &modpack.mods, yes)?;
    confirm_replace(&ctx.host, &installed, yes)?;
    let _progress = ctx.out.track_progress(&ctx.host);
    ctx.host.install_modpack(modpack).await?;
    Ok(Report::message(format!("Installed {installed}.")))
}

/// Quotes an argument for the shell the hint is pasted into: PowerShell on
/// Windows, a POSIX shell elsewhere.
fn shell_quote(arg: &str) -> String {
    shell_quote_for(arg, cfg!(windows))
}

/// Single quotes keep everything literal in both. A POSIX shell ends them at
/// the next `'`, so an embedded one closes, is escaped, and reopens them.
/// PowerShell doubles it, and reads the typographic single quotes as quotes
/// too. Control characters are dropped: a line break would split the command.
fn shell_quote_for(arg: &str, powershell: bool) -> String {
    let mut quoted = String::from("'");
    for ch in arg.chars().filter(|ch| !ch.is_control()) {
        match ch {
            '\'' if !powershell => quoted.push_str(r"'\''"),
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' if powershell => {
                quoted.push(ch);
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    quoted.push('\'');
    quoted
}

/// Asks before installing a pack whose files Quadrant can't vouch for: mods
/// without a hash, Online mods that download from any host, and files someone
/// uploaded to Quadrant. The CLI does not read the account's own uploads, so
/// it names every uploaded file.
pub fn confirm_unverifiable_files(ctx: &Ctx, mods: &[InstalledMod], yes: bool) -> Result<()> {
    if let Some(warning) = unverifiable_files_warning(mods) {
        ctx.out.note(warning);
        confirm("Install it anyway?", yes)?;
    }
    Ok(())
}

fn unverifiable_files_warning(mods: &[InstalledMod]) -> Option<String> {
    let review = review_incoming_mods(&[], mods, &Default::default());
    let list = |lines: Vec<String>| {
        lines
            .iter()
            .map(|line| format!("  {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut paragraphs = Vec::new();
    if !review.unverified.is_empty() {
        paragraphs.push(format!(
            "Quadrant can't verify these files. The pack was shared from an older version of Quadrant.\n{}",
            list(review.unverified.iter().map(|mod_| mod_.display_name().to_string()).collect())
        ));
    }
    if !review.online.is_empty() {
        paragraphs.push(format!(
            "These mods download from links, not from Modrinth or CurseForge:\n{}",
            list(
                review
                    .online
                    .iter()
                    .map(|mod_| {
                        let host = url::Url::parse(&mod_.download_url)
                            .ok()
                            .and_then(|url| url.host_str().map(ToOwned::to_owned))
                            .unwrap_or_else(|| mod_.download_url.clone());
                        format!("{} ({host})", mod_.display_name())
                    })
                    .collect()
            )
        ));
    }
    if !review.uploaded_by_others.is_empty() {
        paragraphs.push(format!(
            "These files were uploaded to Quadrant by someone, and are not published on Modrinth or CurseForge:\n{}",
            list(
                review
                    .uploaded_by_others
                    .iter()
                    .map(|mod_| mod_.display_name().to_string())
                    .collect()
            )
        ));
    }
    (!paragraphs.is_empty()).then(|| paragraphs.join("\n\n"))
}

/// Installing a modpack over a local one with the same name rewrites its mod
/// list and deletes the files of its mods the new list lacks, so it asks
/// first, even about the pack's own copy: that one can hold changes that were
/// never synced.
pub fn confirm_replace(host: &QuadrantHost, name: &str, yes: bool) -> Result<()> {
    if host.replaced_by_install(name, None)? != Replaced::Nothing {
        confirm(
            &format!("Replace the local modpack {name}? Its mods the new copy lacks are deleted."),
            yes,
        )?;
    }
    Ok(())
}

fn describe_modpack<const N: usize>(modpack: &LocalModpack, rows: &[[String; N]]) -> String {
    let flags = modpack_flags(modpack);
    let mut text = format!(
        "{}  {}  {}{}{flags}\n{}",
        modpack.name,
        modpack.version,
        modpack.mod_loader,
        if flags.is_empty() { "" } else { "  " },
        mod_count(modpack.mods.len())
    );
    if !rows.is_empty() {
        text.push_str("\n\n");
        text.push_str(&table(rows));
    }
    text
}

fn mod_count(count: usize) -> String {
    if count == 1 {
        "1 mod".to_string()
    } else {
        format!("{count} mods")
    }
}

fn installed_rows(mods: &[InstalledMod]) -> Vec<[String; 4]> {
    mods.iter()
        .map(|mod_| {
            [
                mod_.name.clone(),
                mod_.id.clone(),
                args::source_name(&mod_.source).to_string(),
                file_name(&mod_.download_url),
            ]
        })
        .collect()
}

/// The file a modpack entry was installed from, which says more than the
/// provider's version label (a date on CurseForge, an opaque id on Modrinth).
fn installed_file(modpack: &LocalModpack, id: &str) -> String {
    modpack
        .mods
        .iter()
        .find(|mod_| mod_.id == id)
        .map(|mod_| file_name(&mod_.download_url))
        .unwrap_or_default()
}

fn file_name(download_url: &str) -> String {
    let encoded = download_url.rsplit('/').next().unwrap_or(download_url);
    urlencoding::decode(encoded)
        .map(|name| name.into_owned())
        .unwrap_or_else(|_| encoded.to_string())
}

fn modpack_flags(modpack: &LocalModpack) -> String {
    let mut flags = Vec::new();
    if modpack.is_applied {
        flags.push("applied".to_string());
    }
    if let Some(at) = modpack.synced_at() {
        flags.push(format!("synced {}", date(at)));
    }
    if modpack.unknown_mods {
        flags.push("untracked files".to_string());
    }
    flags.join(", ")
}

pub fn valid_name(name: &str) -> Result<String> {
    clean_name(name).ok_or_else(|| ErrorCode::InvalidModpackName.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neither can be looked up anywhere, which is no failure.
    #[tokio::test]
    async fn links_and_uploads_are_listed_as_what_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        for (name, source) in [("Link", ModSource::Online), ("Mine", ModSource::Quadrant)] {
            let entry = InstalledMod {
                name: name.to_string(),
                ..InstalledMod::minimal(
                    name.to_lowercase(),
                    source,
                    format!("https://files.example.com/{name}.jar"),
                )
            };
            host.register_mod(entry, "Pack".to_string()).await.unwrap();
        }
        let text = |report: Report| {
            let text = report.rendered(false).unwrap().unwrap();
            ctx.out.print(report).unwrap();
            text
        };

        let updates = updates(&ctx, "Pack", true).await.unwrap();
        assert_eq!(
            text(updates),
            "Link  Link.jar  a link\nMine  Mine.jar  an uploaded file"
        );
        let show = ModpackCommand::Show {
            name: "Pack".to_string(),
            no_details: false,
        };
        assert_eq!(
            text(run(show, &ctx).await.unwrap()),
            "Pack  1.21.1  Fabric\n2 mods\n\n\
             Link  link  online    Link.jar\nMine  mine  quadrant  Mine.jar"
        );
    }

    #[test]
    fn an_update_is_the_project_and_its_new_file() {
        let link = InstalledMod::minimal(
            "sodium".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/sodium.jar".to_string(),
        );
        let update = serde_json::to_value(Update {
            project: Project::from(&link),
            new_version: None,
        })
        .unwrap();
        assert_eq!(update["id"], "sodium");
        assert_eq!(update["newVersion"], serde_json::Value::Null);
    }

    #[test]
    fn installs_name_the_files_quadrant_cant_verify() {
        let verified = InstalledMod {
            sha512: Some("hash".to_string()),
            ..InstalledMod::minimal(
                "sodium".to_string(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/sodium.jar".to_string(),
            )
        };
        assert_eq!(
            unverifiable_files_warning(std::slice::from_ref(&verified)),
            None
        );

        let old = InstalledMod {
            name: "Lithium".to_string(),
            ..InstalledMod::minimal(
                "lithium".to_string(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/lithium.jar".to_string(),
            )
        };
        let link = InstalledMod {
            sha512: Some("hash".to_string()),
            ..InstalledMod::minimal(
                "link".to_string(),
                ModSource::Online,
                "https://files.example.com/link.jar".to_string(),
            )
        };
        assert_eq!(
            unverifiable_files_warning(&[verified, old, link]).unwrap(),
            "Quadrant can't verify these files. The pack was shared from an older version of Quadrant.\n  Lithium\n\nThese mods download from links, not from Modrinth or CurseForge:\n  link (files.example.com)"
        );
    }

    #[test]
    fn shell_quoting_keeps_arguments_literal() {
        assert_eq!(shell_quote_for("Bob's Pack", false), r"'Bob'\''s Pack'");
        assert_eq!(
            shell_quote_for(r#"$HOME `x` "y""#, false),
            r#"'$HOME `x` "y"'"#
        );
        assert_eq!(shell_quote_for("", false), "''");
        assert_eq!(shell_quote_for("a\nb\x1b[2J", false), "'ab[2J'");
    }

    #[test]
    fn powershell_quoting_doubles_every_kind_of_single_quote() {
        assert_eq!(shell_quote_for("Bob's Pack", true), "'Bob''s Pack'");
        assert_eq!(
            shell_quote_for("a\u{2019}; x; \u{2018}b", true),
            "'a\u{2019}\u{2019}; x; \u{2018}\u{2018}b'"
        );
        assert_eq!(shell_quote_for("$HOME `x`", true), "'$HOME `x`'");
    }
}
