use anyhow::{Error, Result, anyhow, bail};
use clap::{Args, Subcommand};
use quadrant_core::{
    content::{ContentLocation, ContentLocationKind, parse_location_id},
    loose::LooseFile,
    models::{FileInPack, ModType},
};
use quadrant_host::AbsentIn;

use crate::{
    Ctx, args,
    deleted::ways_back,
    i18n,
    loose::{self, RuleArgs},
    output::{Report, confirm, table},
};

#[derive(Debug, Subcommand)]
pub enum ContentCommand {
    /// List installed resource packs and shader packs in every location.
    List {
        /// Only list the locations.
        #[arg(long)]
        no_files: bool,
    },
    /// Copy packs from one location to another, skipping ones already there.
    Copy {
        /// Location id, as `quadrantmc content list` shows it.
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        /// resourcepack or shaderpack
        #[arg(long = "type", value_parser = args::pack_type)]
        mod_type: ModType,
        #[arg(required_unless_present = "all")]
        files: Vec<String>,
        /// Copy every pack of that type.
        #[arg(long, conflicts_with = "files")]
        all: bool,
    },
    /// Turn packs on.
    On {
        #[command(flatten)]
        packs: PacksRef,
    },
    /// Turn packs off without deleting them.
    Off {
        #[command(flatten)]
        packs: PacksRef,
    },
    /// Show what the packs of a location are and which have an update.
    Updates {
        #[command(flatten)]
        place: Place,
    },
    /// Update packs of a location. One that is chosen in the game stays so.
    Update {
        #[command(flatten)]
        place: Place,
        /// Only these [default: all of them]
        files: Vec<String>,
    },
    /// Decide which updates a pack gets.
    Rules {
        #[command(flatten)]
        place: Place,
        file: String,
        #[command(flatten)]
        rules: RuleArgs,
    },
    /// Delete packs from a location. They can be put back for 30 days.
    Delete {
        #[arg(long)]
        location: String,
        /// resourcepack or shaderpack
        #[arg(long = "type", value_parser = args::pack_type)]
        mod_type: ModType,
        #[arg(required = true)]
        files: Vec<String>,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Print the folder a location keeps a pack type in.
    Folder {
        #[arg(long)]
        location: String,
        /// resourcepack or shaderpack
        #[arg(long = "type", value_parser = args::pack_type)]
        mod_type: ModType,
        /// Open it in the file manager.
        #[arg(long)]
        open: bool,
    },
}

/// One type of packs in one location.
#[derive(Debug, Args)]
pub struct Place {
    /// Location id, as `quadrantmc content list` shows it.
    #[arg(long)]
    location: String,
    /// resourcepack or shaderpack
    #[arg(long = "type", value_parser = args::pack_type)]
    mod_type: ModType,
}

#[derive(Debug, Args)]
pub struct PacksRef {
    #[command(flatten)]
    place: Place,
    #[arg(required = true)]
    files: Vec<String>,
}

pub async fn run(command: ContentCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        ContentCommand::List { no_files } => {
            let locations = host.get_installed_content(!no_files)?;
            Report::new(&locations, |locations| {
                locations
                    .iter()
                    .map(|location| describe_location(location, !no_files))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
        }
        ContentCommand::Copy {
            from,
            to,
            mod_type,
            files,
            all,
        } => {
            let locations = host.get_installed_content(true)?;
            let source_files = file_names(&locations, &from, mod_type)?;
            let already_there = file_names(&locations, &to, mod_type)?;
            let wanted = if all { source_files } else { files };
            let to_copy: Vec<String> = wanted
                .into_iter()
                .filter(|file| !already_there.contains(file))
                .collect();
            if to_copy.is_empty() {
                return Ok(Report::message("Nothing to copy."));
            }
            let copied = host.copy_content(&from, &to, mod_type, to_copy).await?;
            Report::new(&copied, |copied| {
                format!("Copied {} to {to}.", packs(*copied))
            })
        }
        ContentCommand::On { packs } => switch(ctx, packs, true).await,
        ContentCommand::Off { packs } => switch(ctx, packs, false).await,
        ContentCommand::Updates { place } => {
            let Place { location, mod_type } = place;
            let locations = host.get_installed_content(true)?;
            let files = file_names(&locations, &location, mod_type)?;
            let found = host.check_content(&location, mod_type, files).await?;
            loose::report(&found, ctx)
        }
        ContentCommand::Update { place, mut files } => {
            let Place { location, mod_type } = place;
            if files.is_empty() {
                let locations = host.get_installed_content(true)?;
                files = file_names(&locations, &location, mod_type)?;
            }
            check_location(&location)?;
            let found = host.check_content(&location, mod_type, files).await?;
            let _progress = ctx.out.track_progress(host);
            let update =
                async |file: &LooseFile| host.update_content(&location, mod_type, file).await;
            loose::update(&found, ctx, update).await
        }
        ContentCommand::Rules { place, file, rules } => {
            let Place { location, mod_type } = place;
            check_location(&location)?;
            let found = host.check_content(&location, mod_type, vec![file]).await?;
            let file = loose::only(found)?;
            let (project, rules) = rules.decide(&file)?;
            host.set_content_rules(&location, mod_type, project, rules)?;
            Report::new(&rules, |rules| {
                loose::describe_rules(&file.file_name, *rules)
            })
        }
        ContentCommand::Delete {
            location,
            mod_type,
            files,
            yes,
        } => {
            check_location(&location)?;
            confirm(
                &format!("Delete {} from {location}?", files.join(", ")),
                yes,
            )?;
            let deleted = host.delete_content(&location, mod_type, files).await?;
            Report::new(&deleted.len(), |deleted| {
                format!("Deleted {}. {}", packs(*deleted), ways_back())
            })
        }
        ContentCommand::Folder {
            location,
            mod_type,
            open,
        } => {
            check_location(&location)?;
            let folder = host.content_folder(&location, mod_type)?;
            if open {
                std::fs::create_dir_all(&folder)?;
                open::that_detached(&folder)?;
            }
            Report::new(&folder, |folder| folder.display().to_string())
        }
    }
}

async fn switch(ctx: &Ctx, packs: PacksRef, on: bool) -> Result<Report> {
    let Place { location, mod_type } = packs.place;
    check_location(&location)?;
    let files = packs.files;
    ctx.host
        .switch_content(&location, mod_type, &files, on)
        .await?;
    let state = if on { "on" } else { "off" };
    Ok(Report::message(format!(
        "Turned {} {state}.",
        files.join(", ")
    )))
}

/// Says which files of the modpack its games don't have, once it was changed or
/// applied.
pub async fn note_absent(ctx: &Ctx, modpack: &str) {
    match ctx.host.absent_content(modpack).await {
        Ok(absent) => {
            let names = |files: &[FileInPack]| {
                let names: Vec<_> = files.iter().map(ToString::to_string).collect();
                names.join(", ")
            };
            for AbsentIn { location, content } in absent {
                let title = title(&location);
                if !content.kept_out.is_empty() {
                    ctx.out.note(format!(
                        "{title} already has other files called {}. They stay, and those of {modpack} aren't used there.",
                        names(&content.kept_out)
                    ));
                }
                if !content.missing.is_empty() {
                    ctx.out.warn(format!(
                        "{title} didn't get {} of {modpack}. If the game is running, close it. Applying the modpack again tries once more.",
                        names(&content.missing)
                    ));
                }
            }
        }
        Err(error) => ctx.out.warn(format!(
            "Couldn't check what the games of {modpack} have: {}",
            i18n::describe(error)
        )),
    }
}

/// The host's own error for a malformed id speaks of a download.
pub fn check_location(id: &str) -> Result<()> {
    parse_location_id(id)
        .map(|_| ())
        .ok_or_else(|| no_location(id))
}

fn no_location(id: &str) -> Error {
    anyhow!("no content location {id:?}; `quadrantmc content list` shows them")
}

fn file_names(locations: &[ContentLocation], id: &str, mod_type: ModType) -> Result<Vec<String>> {
    let location = locations
        .iter()
        .find(|location| location.id == id)
        .ok_or_else(|| no_location(id))?;
    let Some(section) = location
        .sections
        .iter()
        .find(|section| section.mod_type == mod_type)
    else {
        bail!("{id} has no {} folder", mod_type.modrinth_name());
    };
    Ok(section
        .files
        .iter()
        .map(|file| file.file_name.clone())
        .collect())
}

fn title(location: &ContentLocation) -> String {
    match location.kind {
        ContentLocationKind::Minecraft => "Minecraft".to_string(),
        ContentLocationKind::Prism => format!("Prism: {}", location.name),
        #[cfg(feature = "launcher")]
        ContentLocationKind::Instance => format!("Instance: {}", location.name),
    }
}

fn describe_location(location: &ContentLocation, with_files: bool) -> String {
    let mut text = format!("{} [{}]\n{}", title(location), location.id, location.path);
    if !with_files {
        return text;
    }
    for section in &location.sections {
        let heading = match section.mod_type {
            ModType::ShaderPack => "Shader packs",
            _ => "Resource packs",
        };
        text.push_str(&format!("\n  {heading} ({})", section.files.len()));
        let rows: Vec<[String; 3]> = section
            .files
            .iter()
            .map(|file| {
                let size = if file.is_directory {
                    "folder".to_string()
                } else {
                    format_size(file.size)
                };
                let state = [
                    (!file.is_on).then_some("off"),
                    file.is_of_modpack.then_some("of the modpack"),
                ];
                let state: Vec<_> = state.into_iter().flatten().collect();
                [format!("    {}", file.file_name), size, state.join(", ")]
            })
            .collect();
        if !rows.is_empty() {
            text.push('\n');
            text.push_str(&table(&rows));
        }
    }
    text
}

fn packs(count: usize) -> String {
    if count == 1 {
        "1 pack".to_string()
    } else {
        format!("{count} packs")
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unknown_location_is_named_by_every_command() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let nowhere = || "nowhere".to_string();
        let mod_type = ModType::ShaderPack;
        let commands = [
            ContentCommand::Copy {
                from: nowhere(),
                to: nowhere(),
                mod_type,
                files: Vec::new(),
                all: true,
            },
            ContentCommand::Delete {
                location: nowhere(),
                mod_type,
                files: vec!["a.zip".to_string()],
                yes: true,
            },
            ContentCommand::Folder {
                location: nowhere(),
                mod_type,
                open: false,
            },
        ];
        for command in commands {
            let Err(error) = run(command, &ctx).await else {
                panic!("there is no such location");
            };
            assert!(error.to_string().contains("no content location"), "{error}");
        }
    }

    #[tokio::test]
    async fn a_pack_is_turned_off_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let folder = dir.path().join("mc/resourcepacks");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Faithful.zip"), "pack").unwrap();
        let place = || Place {
            location: "minecraft".to_string(),
            mod_type: ModType::ResourcePack,
        };
        let files = || vec!["Faithful.zip".to_string()];
        let text = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, Error>(report.rendered(false)?.unwrap_or_default())
        };
        let list = async || {
            text(ContentCommand::List { no_files: false })
                .await
                .unwrap()
        };
        assert!(!list().await.contains("  off"));
        let packs = PacksRef {
            place: place(),
            files: files(),
        };
        text(ContentCommand::Off { packs }).await.unwrap();
        assert!(list().await.contains("  off"), "{}", list().await);
        // No site is on, so nobody knows it.
        let updates = text(ContentCommand::Updates { place: place() }).await;
        assert!(updates.unwrap().contains("unknown"));

        let delete = ContentCommand::Delete {
            location: "minecraft".to_string(),
            mod_type: ModType::ResourcePack,
            files: files(),
            yes: true,
        };
        let deleted = text(delete).await.unwrap();
        assert!(deleted.contains("deleted list"), "{deleted}");
        assert!(!list().await.contains("Faithful"));
    }

    #[test]
    fn sizes_use_binary_units() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }
}
