use std::{collections::BTreeMap, path::Path};

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use futures::future::join_all;
use quadrant_core::{
    error::ErrorCode,
    install::modpack::Replaced,
    links::{parse_share_code, share_link},
    models::{InstalledMod, LocalModpack, ModLoader, ModSource, ModType, PrereleaseChoice},
    modpacks::{export::Extras, listing_order, review::review_incoming_mods},
    pack_dir::clean_name,
    providers::{Project, get_versions},
};
use quadrant_host::QuadrantHost;
use serde::Serialize;
use serde_json::Value;

use crate::{
    Ctx, args,
    compare::{self, CompareArgs},
    content::note_absent,
    deleted::way_back,
    look::{Paint, heading, table},
    notes::{NoteArgs, TagArgs, describe_note},
    output::{Report, confirm, date},
    pack_files::{self, AddFileArgs, ExportArgs, FileOptions, InstallPackArgs, MissingArgs},
    pack_history,
    pack_moves::{self, MoveArgs},
    pack_server::{in_words, note_received, note_shared},
    prism::require_others,
    updates::updates,
};

const WINDOWS_APPLY_HELP: &str =
    "https://github.com/QuadrantMC/quadrant/wiki/Fixing-Windows-issues";

#[derive(Debug, Subcommand)]
pub enum ModpackCommand {
    /// List modpacks, the applied one first, then the most recently synced.
    List {
        /// Only modpacks with this text in their name, version, loader, note or
        /// tags.
        #[arg(long)]
        query: Option<String>,
        /// Include the empty "free" modpack that `modpack clear` applies.
        #[arg(long)]
        include_free: bool,
    },
    /// Show a modpack with its mods, resource packs and shaders.
    Show {
        name: String,
        /// List them as the modpack file records them, without asking the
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
    /// List what was changed in a modpack, the latest first, with the number
    /// that `modpack go-back` takes.
    History {
        name: String,
        /// Show what going back to before this change would change now.
        point: Option<u32>,
    },
    /// Make a modpack what it was before a change, which undoes the later ones
    /// too. This can be undone the same way.
    GoBack {
        name: String,
        /// The number of the change, from `modpack history`.
        point: u32,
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
    /// Make a copy of a modpack for another Minecraft version or loader. The
    /// modpack itself stays as it is.
    Move(MoveArgs),
    /// Show what another modpack has that one of yours doesn't.
    Compare(CompareArgs),
    /// Export a modpack as a file, for Quadrant or for other launchers.
    Export(ExportArgs),
    /// List what has a newer file for the modpack's version and loader.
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
    Share {
        name: String,
        /// Include what is turned off. Whoever installs it has it turned on.
        #[arg(long)]
        with_off: bool,
        /// Leave out the name and address of the server that the modpack is for.
        #[arg(long, hide = true)]
        without_server: bool,
    },
    /// Install a modpack from a Quadrant Share code or link, or from a file.
    Import {
        /// A 7-digit code, a https://usequadrant.dev/modpack/<code> link, or a
        /// .mrpack, a CurseForge .zip or an export of Quadrant's own.
        code: String,
        /// Install under a different name.
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        options: FileOptions,
        /// Replace a local modpack with the same name without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// Show or set the server that the modpack is for. Who gets the modpack gets
    /// its address too.
    #[cfg(feature = "launcher")]
    #[command(hide = true)]
    Server(crate::pack_server::ServerArgs),
    /// Make a dedicated server of a modpack: a folder with its mods, its loader
    /// and Minecraft's server.
    #[cfg(feature = "launcher")]
    #[command(hide = true)]
    ExportServer(crate::server_pack::ExportServerArgs),
    /// Install a modpack from CurseForge or Modrinth.
    Install(InstallPackArgs),
    /// Add mods, resource packs and shaders from files on this computer.
    AddFile(AddFileArgs),
    /// List the files an imported modpack misses, and add the ones you got.
    Missing(MissingArgs),
    /// Show or write the note about a modpack.
    Note {
        name: String,
        #[command(flatten)]
        note: NoteArgs,
    },
    /// Show, add or remove the tags of a modpack.
    Tag {
        name: String,
        #[command(flatten)]
        tags: TagArgs,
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
            for modpack in &mut modpacks {
                modpack.server = modpack.server.take().filter(|_| host.shows_launcher());
            }
            if modpacks.is_empty() {
                ctx.out
                    .note("No modpacks yet; `quadrantmc modpack create` makes one.");
            } else if let Some(query) = query {
                modpacks.retain(|modpack| modpack.matches(&query));
                if modpacks.is_empty() {
                    ctx.out.note(format!("No modpack has \"{query}\" in it."));
                }
            }
            Report::new(&modpacks, |modpacks| {
                let rows: Vec<[String; 5]> = modpacks
                    .iter()
                    .map(|modpack| {
                        [
                            modpack.name.clone(),
                            modpack.version.clone(),
                            modpack.mod_loader.to_string(),
                            contents(&modpack.mods),
                            modpack_flags(modpack),
                        ]
                    })
                    .collect();
                table(["Name", "Minecraft", "Loader", "Contents", "State"], &rows)
            })
        }
        ModpackCommand::Show { name, no_details } => {
            let mut modpack = find_modpack(host, &name).await?;
            modpack.server = modpack.server.filter(|_| host.shows_launcher());
            if no_details {
                let report = Report::new(&modpack, |modpack| {
                    let mods: Vec<_> = modpack.mods.iter().map(Project::from).collect();
                    describe_modpack(modpack, &mods)
                })?;
                return Ok(report.with_data(|shown| mark_states(shown, &modpack)));
            }
            let lookups = join_all(modpack.mods.iter().map(project_of)).await;
            let (found, _) = answered(ctx, &modpack, |label| format!("look up {label}"), lookups);
            let mut mods: Vec<Project> = found.into_iter().map(|(_, project)| project).collect();
            mods.sort_by_key(|mod_| std::cmp::Reverse(mod_.download_count));
            let shown = ModpackWithMods { modpack, mods };
            let report = Report::new(&shown, |shown| {
                describe_modpack(&shown.modpack, &shown.mods)
            })?;
            Ok(report.with_data(|value| mark_states(value, &shown.modpack)))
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
            find_modpack(host, &name).await?;
            host.update_modpack(name, rename, version, loader).await?;
            Ok(Report::message(format!("Updated {new_name}.")))
        }
        ModpackCommand::History { name, point } => pack_history::history(ctx, &name, point).await,
        ModpackCommand::GoBack { name, point } => pack_history::go_back(ctx, &name, point).await,
        ModpackCommand::Delete { name, yes } => {
            find_modpack(host, &name).await?;
            confirm(&format!("Delete the modpack {name} and its files?"), yes)?;
            let deleted = host.move_modpack_to_deleted(&name)?;
            Report::new(&deleted, |deleted| {
                format!("Deleted {name}. {}", way_back(deleted))
            })
        }
        ModpackCommand::Apply { name } => {
            require_others(host)?;
            if find_modpack(host, &name).await?.is_applied {
                note_absent(ctx, &name).await;
                return Ok(Report::message(format!("{name} is already applied.")));
            }
            explain_apply(ctx, host.frontend_apply_modpack(name.clone()))?;
            note_absent(ctx, &name).await;
            Ok(Report::message(format!("Applied {name}.")))
        }
        ModpackCommand::Clear => {
            require_others(host)?;
            explain_apply(ctx, host.clear_applied_modpack().await)?;
            Ok(Report::message("Cleared the mods folder."))
        }
        ModpackCommand::Move(request) => pack_moves::move_modpack(ctx, request).await,
        ModpackCommand::Compare(request) => compare::compare(ctx, request).await,
        ModpackCommand::Export(request) => pack_files::export(ctx, request).await,
        ModpackCommand::Updates { name, apply } => {
            let modpack = find_modpack(host, &name).await?;
            updates(ctx, &modpack, None, apply).await
        }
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
        ModpackCommand::Share {
            name,
            with_off,
            without_server,
        } => {
            ctx.require_account_build()?;
            ctx.require_api_key()?;
            let extras = Extras {
                off: with_off,
                server: !without_server,
            };
            if extras.server {
                note_shared(ctx, &name).await?;
            }
            let response = host.share_modpack_with(&name, extras).await?;
            let shared = Shared {
                url: share_link(response.code),
                code: response.code,
                uses_left: response.uses_left,
            };
            Report::new(&shared, |shared| {
                format!("{}\n{} uses left", shared.url, shared.uses_left)
            })
        }
        ModpackCommand::Import {
            code,
            name,
            options,
            yes,
        } => {
            let file = Path::new(&code);
            if parse_share_code(&code).is_none() && file.is_file() {
                pack_files::import_file(ctx, file, name, &options, yes).await
            } else {
                import(ctx, &code, name, yes).await
            }
        }
        #[cfg(feature = "launcher")]
        ModpackCommand::Server(args) => crate::pack_server::run(args, ctx).await,
        #[cfg(feature = "launcher")]
        ModpackCommand::ExportServer(args) => crate::server_pack::run(args, ctx).await,
        ModpackCommand::Install(request) => pack_files::install(ctx, request).await,
        ModpackCommand::AddFile(request) => pack_files::add_file(ctx, request).await,
        ModpackCommand::Missing(request) => pack_files::missing(ctx, request).await,
        ModpackCommand::Note { name, note } => {
            note.run(ctx, &find_modpack(host, &name).await?, None)
        }
        ModpackCommand::Tag { name, tags } => {
            tags.run(ctx, &find_modpack(host, &name).await?, None)
        }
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
    let mut modpacks = host.get_modpacks(false).await?;
    match modpacks.iter().position(|modpack| modpack.name == name) {
        Some(place) => Ok(modpacks.swap_remove(place)),
        None => Err(NoModpack::new(name, modpacks.iter().map(|it| &it.name)).into()),
    }
}

/// A name that no modpack has, and the one that was probably meant.
#[derive(Debug)]
pub struct NoModpack {
    name: String,
    meant: Option<String>,
}

impl NoModpack {
    pub const CODE: ErrorCode = ErrorCode::ModpackMissing;

    pub fn new<'a>(name: &str, names: impl IntoIterator<Item = &'a String>) -> Self {
        let wanted = name.to_lowercase();
        let likeness = |other: &str| strsim::jaro_winkler(&wanted, &other.to_lowercase());
        let meant = names
            .into_iter()
            .map(|other| (likeness(other), other))
            .filter(|(likeness, _)| *likeness > 0.8)
            .max_by(|one, other| one.0.total_cmp(&other.0))
            .map(|(_, name)| name.clone());
        Self {
            name: name.to_string(),
            meant,
        }
    }
}

impl std::fmt::Display for NoModpack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "There is no modpack called \"{}\".", self.name)?;
        match &self.meant {
            Some(meant) => write!(f, " Did you mean \"{meant}\"?"),
            None => write!(f, " `quadrantmc modpack list` shows those there are."),
        }
    }
}

impl std::error::Error for NoModpack {}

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
            "expected a 7-digit share code, a {} link or a modpack's file",
            share_link("<code>")
        )
    })?;
    ctx.require_api_key()?;
    let mut modpack = ctx.host.account().get_quadrant_share_modpack(&code).await?;
    if let Some(name) = name {
        modpack.name = valid_name(&name)?;
    }
    let installed = modpack.name.clone();
    note_received(ctx, modpack.server.as_ref());
    confirm_unverifiable_files(ctx, &modpack.mods, yes)?;
    confirm_replace(&ctx.host, &installed, yes)?;
    let _progress = ctx.out.track_progress(&ctx.host);
    ctx.host.install_modpack(modpack).await?;
    note_absent(ctx, &installed).await;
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
            "These files download from links, not from Modrinth or CurseForge:\n{}",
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
            &format!("Replace the local modpack {name}? What the new copy lacks of it is deleted."),
            yes,
        )?;
    }
    Ok(())
}

fn describe_modpack(modpack: &LocalModpack, projects: &[Project]) -> String {
    let flags = modpack_flags(modpack);
    let mut text = format!(
        "{}  {}  {}{}{flags}\n{}",
        heading(&modpack.name),
        modpack.version,
        modpack.mod_loader,
        if flags.is_empty() { "" } else { "  " },
        mods_and_off(modpack)
    );
    if let Some(server) = &modpack.server {
        text.push_str(&format!("\nFor {}", in_words(server)));
    }
    if !modpack.notes.pack.is_empty() {
        text.push_str(&format!("\n\n{}", describe_note(&modpack.notes.pack)));
    }
    for (mod_type, title) in [
        (ModType::Mod, ""),
        (ModType::ResourcePack, "Resource packs"),
        (ModType::ShaderPack, "Shaders"),
    ] {
        let rows: Vec<_> = projects
            .iter()
            .filter_map(|project| {
                let mut mods = modpack.mods.iter();
                let is_it = |entry: &&InstalledMod| {
                    entry.id == project.id && entry.source == project.source
                };
                let entry = mods.find(is_it)?;
                (entry.content_type() == mod_type).then(|| mod_row(modpack, entry, project))
            })
            .collect();
        if !rows.is_empty() {
            if !title.is_empty() {
                text.push_str(&format!("\n\n{}", heading(title)));
            }
            let gap = if title.is_empty() { "\n\n" } else { "\n" };
            text.push_str(&format!(
                "{gap}{}",
                table(["Name", "ID", "From", "File", "State"], &rows)
            ));
        }
    }
    text
}

fn mods_and_off(modpack: &LocalModpack) -> String {
    let mods = contents(&modpack.mods);
    match modpack.mods_off().count() {
        0 => mods,
        off => format!("{mods}, {off} off"),
    }
}

/// How much a modpack has of each type.
fn contents(mods: &[InstalledMod]) -> String {
    let counts = [
        (ModType::Mod, "mod"),
        (ModType::ResourcePack, "resource pack"),
        (ModType::ShaderPack, "shader"),
    ];
    let counts: Vec<_> = counts
        .into_iter()
        .filter_map(|(mod_type, name)| {
            let of_type = mods.iter().filter(|entry| entry.content_type() == mod_type);
            match of_type.count() {
                0 => None,
                1 => Some(format!("1 {name}")),
                count => Some(format!("{count} {name}s")),
            }
        })
        .collect();
    if counts.is_empty() {
        return "0 mods".to_string();
    }
    counts.join(", ")
}

/// Says in `shown` which of its mods are off or locked.
fn mark_states(shown: &mut Value, modpack: &LocalModpack) {
    let mods = shown.get_mut("mods").and_then(Value::as_array_mut);
    for mod_ in mods.into_iter().flatten() {
        let entry = modpack
            .mods
            .iter()
            .find(|entry| mod_["id"] == entry.id.as_str());
        let Some(state) = entry.map(|entry| modpack.state_of(entry)) else {
            continue;
        };
        if state.is_off {
            mod_["isOff"] = true.into();
        }
        if state.locked {
            mod_["locked"] = true.into();
        }
    }
}

/// A mod of the pack, with the file it was installed from, which says more
/// than the provider's version label (a date on CurseForge, an opaque id on
/// Modrinth), and how it is here.
fn mod_row(modpack: &LocalModpack, entry: &InstalledMod, project: &Project) -> [String; 5] {
    [
        project.name.clone(),
        project.id.clone(),
        args::source_name(&project.source).to_string(),
        file_name(&entry.download_url),
        mod_state(modpack, entry),
    ]
}

fn mod_state(modpack: &LocalModpack, entry: &InstalledMod) -> String {
    let state = modpack.state_of(entry);
    let prereleases = match state.prereleases {
        PrereleaseChoice::AsInSettings => None,
        PrereleaseChoice::Always => Some("prereleases always"),
        PrereleaseChoice::Never => Some("prereleases never"),
    };
    let note = modpack.notes.of(entry);
    let has_text = note.is_some_and(|note| !note.text.is_empty());
    let says = [
        state.is_off.then_some("off"),
        state.locked.then_some("locked"),
        prereleases,
        has_text.then_some("has a note"),
    ];
    let tags = note.into_iter().flat_map(|note| &note.tags);
    let says: Vec<_> = says
        .into_iter()
        .flatten()
        .map(str::to_string)
        .chain(tags.map(|tag| format!("#{tag}")))
        .collect();
    says.join(", ")
}

/// The address can be a stranger's, and a line break in it would look like
/// another row.
pub fn file_name(download_url: &str) -> String {
    let encoded = download_url.rsplit('/').next().unwrap_or(download_url);
    let mut name = urlencoding::decode(encoded)
        .map(|name| name.into_owned())
        .unwrap_or_else(|_| encoded.to_string());
    name.retain(|it| !it.is_control());
    name
}

fn modpack_flags(modpack: &LocalModpack) -> String {
    let mut flags = Vec::new();
    if modpack.is_applied {
        flags.push(Paint::Good.on("applied"));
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

        let updates = ModpackCommand::Updates {
            name: "Pack".to_string(),
            apply: true,
        };
        assert_eq!(
            text(run(updates, &ctx).await.unwrap()),
            "Link\tLink.jar\ta link\nMine\tMine.jar\tan uploaded file"
        );
        let show = ModpackCommand::Show {
            name: "Pack".to_string(),
            no_details: false,
        };
        assert_eq!(
            text(run(show, &ctx).await.unwrap()),
            "Pack  1.21.1  Fabric\n2 mods\n\n\
             Link\tlink\tonline\tLink.jar\t\nMine\tmine\tquadrant\tMine.jar\t"
        );
    }

    #[tokio::test]
    async fn resource_packs_and_shaders_are_listed_apart() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        for (name, mod_type) in [
            ("Look.zip", ModType::ResourcePack),
            ("one.jar", ModType::Mod),
            ("Glow.zip", ModType::ShaderPack),
        ] {
            let entry = InstalledMod {
                mod_type: mod_type.into(),
                ..InstalledMod::minimal(
                    name.to_string(),
                    ModSource::Online,
                    format!("https://files.example.com/{name}"),
                )
            };
            host.register_mod(entry, "Pack".to_string()).await.unwrap();
        }
        let folder = host.get_modpacks_folder().unwrap().join("Pack");
        std::fs::create_dir_all(folder.join("resourcepacks")).unwrap();
        std::fs::write(folder.join("resourcepacks/Look.zip"), "modpack").unwrap();
        let own = dir.path().join("mc/resourcepacks");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("Look.zip"), "own").unwrap();

        let apply = ModpackCommand::Apply {
            name: "Pack".to_string(),
        };
        run(apply, &ctx).await.unwrap();
        let absent = host.absent_content("Pack").await.unwrap();
        assert_eq!(
            absent[0].content.kept_out[0].to_string(),
            "resourcepacks/Look.zip"
        );
        let show = ModpackCommand::Show {
            name: "Pack".to_string(),
            no_details: true,
        };
        let shown = run(show, &ctx).await.unwrap();
        assert_eq!(
            shown.rendered(false).unwrap().unwrap(),
            "Pack  1.21.1  Fabric  applied\n1 mod, 1 resource pack, 1 shader\n\n\
             one.jar\tone.jar\tonline\tone.jar\t\n\n\
             Resource packs\nLook.zip\tLook.zip\tonline\tLook.zip\t\n\n\
             Shaders\nGlow.zip\tGlow.zip\tonline\tGlow.zip\t"
        );
    }

    #[test]
    fn a_name_that_is_nearly_right_is_suggested() {
        let packs = ["Survival".to_string(), "Create".to_string()];
        let said = |name| NoModpack::new(name, &packs).to_string();
        assert!(said("survival").ends_with("Did you mean \"Survival\"?"));
        assert!(said("Surival").ends_with("Did you mean \"Survival\"?"));
        assert!(said("Skyblock").ends_with("shows those there are."));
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
            "Quadrant can't verify these files. The pack was shared from an older version of Quadrant.\n  Lithium\n\nThese files download from links, not from Modrinth or CurseForge:\n  link (files.example.com)"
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
