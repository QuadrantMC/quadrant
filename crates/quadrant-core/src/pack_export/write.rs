use std::{fmt::Write as _, path::Path};

use serde_json::{Map, Value, json};

use super::{ExportFormat, ExportOptions, ExportPlan, Link, PlannedFile, Way, settings_files};
use crate::{
    Result,
    archive::ArchiveWriter,
    error::ErrorCode,
    events::{HostEvent, Progress},
    fs::hash_file,
    give_up::GiveUp,
    identify::{CURSEFORGE_MANIFEST, MODRINTH_INDEX},
    models::ModLoader,
    on_off::off_name,
    ports::EventSink,
};

/// Writes `plan` to `destination`, which stays as it was until the new file is
/// whole. Fails with [`ErrorCode::LocalFileChanged`] when a mod isn't what it
/// was when the plan was made.
///
/// Progress is told through [`HostEvent::ExportProgress`].
pub fn write(
    plan: &ExportPlan,
    options: &ExportOptions,
    destination: &Path,
    give_up: &GiveUp,
    events: &impl EventSink,
) -> Result<()> {
    log::info!(
        "Exporting \"{}\" to {}",
        plan.modpack,
        destination.display()
    );
    let files: Vec<_> = plan
        .files
        .iter()
        .filter(|file| options.takes(file))
        .collect();
    let (links, copies): (Vec<_>, Vec<_>) =
        files.into_iter().partition(|file| file.way == Way::Link);
    let settings = match &plan.game {
        Some(game) if options.with_settings => settings_files(game)?,
        _ => Vec::new(),
    };

    let mut archive = ArchiveWriter::create(destination)?;
    let mut add_text = |name: &str, text: String| archive.add(name, text.as_bytes(), give_up);
    match plan.format {
        ExportFormat::Modrinth => {
            let index = modrinth_index(plan, options, &links);
            add_text(MODRINTH_INDEX, serde_json::to_string_pretty(&index)?)?;
        }
        ExportFormat::CurseForge => {
            let manifest = curseforge_manifest(plan, options, &links);
            add_text(
                CURSEFORGE_MANIFEST,
                serde_json::to_string_pretty(&manifest)?,
            )?;
            add_text("modlist.html", mod_list(&links))?;
        }
    }
    let total = (copies.len() + settings.len()) as u64 + 1;
    let mut done = 0;
    let mut advance = || {
        done += 1;
        events.publish(HostEvent::ExportProgress(Progress::of(done, total)));
    };
    for file in copies {
        if hash_file(&file.from)?.sha512 != file.sha512 {
            return Err(ErrorCode::LocalFileChanged.into());
        }
        let name = if file.is_on {
            file.target.clone()
        } else {
            off_name(&file.target)
        };
        let contents = std::fs::File::open(&file.from)?;
        archive.add(&format!("overrides/{name}"), contents, give_up)?;
        advance();
    }
    if let Some(game) = &plan.game {
        for path in settings {
            let contents = std::fs::File::open(game.join(&path))?;
            archive.add(&format!("overrides/{path}"), contents, give_up)?;
            advance();
        }
    }
    archive.finish()?;
    events.publish(HostEvent::ExportProgress(Progress::DONE));
    Ok(())
}

fn modrinth_index(plan: &ExportPlan, options: &ExportOptions, links: &[&PlannedFile]) -> Value {
    let files: Vec<_> = links
        .iter()
        .filter_map(|file| {
            let Some(Link::Url(url)) = &file.link else {
                return None;
            };
            let mut entry = json!({
                "path": file.target,
                "hashes": { "sha1": file.sha1, "sha512": file.sha512 },
                "downloads": [url],
                "fileSize": file.size,
            });
            if !file.is_on {
                entry["env"] = json!({ "client": "optional", "server": "optional" });
            }
            Some(entry)
        })
        .collect();
    let mut dependencies = Map::new();
    dependencies.insert(
        "minecraft".to_string(),
        plan.minecraft_version.clone().into(),
    );
    let loader = match plan.mod_loader {
        ModLoader::Fabric => Some("fabric-loader"),
        ModLoader::Quilt => Some("quilt-loader"),
        ModLoader::Forge => Some("forge"),
        ModLoader::NeoForge => Some("neoforge"),
        _ => None,
    };
    if let Some((loader, version)) = loader.zip(plan.loader_version.clone()) {
        dependencies.insert(loader.to_string(), version.into());
    }
    json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": options.version,
        "name": options.name,
        "files": files,
        "dependencies": dependencies,
    })
}

fn curseforge_manifest(
    plan: &ExportPlan,
    options: &ExportOptions,
    links: &[&PlannedFile],
) -> Value {
    let files: Vec<_> = links
        .iter()
        .filter_map(|file| {
            let Some(Link::CurseForge(numbers)) = &file.link else {
                return None;
            };
            Some(json!({
                "projectID": numbers.project,
                "fileID": numbers.file,
                "required": file.is_on,
            }))
        })
        .collect();
    let loaders: Vec<_> = plan
        .loader_version
        .iter()
        .map(|version| {
            let loader = plan.mod_loader.to_string().to_lowercase();
            json!({ "id": format!("{loader}-{version}"), "primary": true })
        })
        .collect();
    json!({
        "minecraft": { "version": plan.minecraft_version, "modLoaders": loaders },
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": options.name,
        "version": options.version,
        "author": "",
        "files": files,
        "overrides": "overrides",
    })
}

/// The list that CurseForge's own exports have for people to read.
fn mod_list(links: &[&PlannedFile]) -> String {
    let mut list = "<ul>\n".to_string();
    for file in links {
        let Some(Link::CurseForge(numbers)) = &file.link else {
            continue;
        };
        let name = file
            .name
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let _ = writeln!(
            list,
            "<li><a href=\"https://www.curseforge.com/projects/{}\">{name}</a></li>",
            numbers.project
        );
    }
    list.push_str("</ul>\n");
    list
}
