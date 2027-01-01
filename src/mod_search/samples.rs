//! Modpacks and rounds made up for tests and pictures.

use std::{io::Write as _, path::Path};

use anyhow::{Context as _, Result};
use quadrant_core::{
    events::{GameEnd, HostEvent, InstanceChange, InstanceEvent},
    launcher::{broken_mod::Crash, instance::Instances},
};
use quadrant_host::{QuadrantHost, launcher::SearchInfo};
use serde_json::json;

/// Makes the modpack in `folder`, which is called like it. Each mod has an id, a
/// name and the id of what it needs.
pub fn make_pack(folder: &Path, mods: &[(&str, &str, &str)]) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let mut entries = Vec::new();
    for (id, name, needs) in mods {
        let file = std::fs::File::create(folder.join(format!("{id}.jar")))?;
        let mut jar = zip::ZipWriter::new(file);
        jar.start_file::<_, ()>("fabric.mod.json", Default::default())?;
        let about = json!({
            "schemaVersion": 1, "id": id, "version": "1.8", "name": name,
            "depends": {*needs: "*"},
        });
        jar.write_all(about.to_string().as_bytes())?;
        jar.finish()?;
        entries.push(json!({
            "name": name, "id": format!("fixture-{id}"), "downloadCount": 0, "version": "1.8",
            "modType": "Mod", "source": "ModSource.modRinth", "slug": id, "thumbnailUrls": [],
            "description": "", "license": "", "modIconUrl": "",
            "downloadUrl": format!("https://cdn.modrinth.com/data/fixture/{id}.jar"),
        }));
    }
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let manifest = json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": name,
        "version": "1.21.1", "modLoader": "Fabric", "mods": entries,
    });
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string())?;
    Ok(())
}

/// Ends the round of `search` as if its game had been played, with this crash if
/// it was one. Returns what the host tells of then.
pub fn end_round(
    host: &QuadrantHost,
    search: &SearchInfo,
    crash: Option<&str>,
) -> Result<HostEvent> {
    let id = &search.stand_in;
    let game = host.launcher().game_folder(id)?;
    let mut above = game.ancestors();
    let folder = above.find(|folder| folder.file_name().is_some_and(|name| name == id.as_str()));
    let data = folder.and_then(|folder| folder.parent()?.parent());
    let instances = Instances::new(data.context("the instance is nowhere")?);
    let crash = crash.map(|error| Crash {
        error: Some(error.to_string()),
    });
    let has_crashed = crash.is_some();
    instances.go_on_searching(id, |rounds| {
        rounds.ended(crash);
        Ok(())
    })?;
    Ok(HostEvent::Instance(InstanceEvent {
        instance: id.clone(),
        change: InstanceChange::Ended(GameEnd {
            exit_code: Some(has_crashed.into()),
            stopped: false,
            crash_report: None,
            seconds_played: 60,
        }),
    }))
}
