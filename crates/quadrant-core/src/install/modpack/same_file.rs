//! Entries of a modpack that name the same file, of which only one can be
//! installed.

use std::collections::{HashMap, hash_map::Entry};

use anyhow::anyhow;

use crate::{
    Result,
    download::safe_download_file_name,
    error::ErrorCode,
    models::{FileInPack, InstalledMod},
    providers::Provider,
};

/// The files of `mods`, in the same order.
pub(super) fn files_of(mods: &[InstalledMod]) -> Result<Vec<FileInPack>> {
    mods.iter().map(file_of).collect()
}

fn file_of(entry: &InstalledMod) -> Result<FileInPack> {
    let name = safe_download_file_name(&entry.download_url, &entry.source)?;
    let file = FileInPack::new(entry.content_type(), &name);
    Ok(file.ok_or(ErrorCode::InvalidRequest)?)
}

/// Leaves one entry of `mods` for each file. A mod listed from both providers keeps the entry
/// from `preferred`. Two that aren't the same mod as far as anyone can tell
/// are an error, since either may be the one that is meant.
pub(super) fn keep_one_per_file(
    mods: &mut Vec<InstalledMod>,
    preferred: Option<Provider>,
) -> Result<()> {
    let mut kept: Vec<InstalledMod> = Vec::with_capacity(mods.len());
    let mut places = HashMap::new();
    for mod_ in mods.iter() {
        let file = file_of(mod_)?;
        // Case-insensitive file systems would download both into one file.
        match places.entry(file.key()) {
            Entry::Vacant(place) => {
                place.insert(kept.len());
                kept.push(mod_.clone());
            }
            Entry::Occupied(place) => {
                let place = *place.get();
                let there = &kept[place];
                let replaces = replaces(mod_, there, preferred)
                    .ok_or_else(|| anyhow!("Duplicate download file name: {file}"))?;
                let dropped = if replaces { there } else { mod_ };
                log::warn!(
                    "{file} is listed twice, so {} from {:?} is left out",
                    dropped.id,
                    dropped.source
                );
                if replaces {
                    kept[place] = mod_.clone();
                }
            }
        }
    }
    *mods = kept;
    Ok(())
}

/// Whether `mod_` is to be installed rather than `there`, which names the same
/// file, or `None` when nothing tells which.
fn replaces(
    mod_: &InstalledMod,
    there: &InstalledMod,
    preferred: Option<Provider>,
) -> Option<bool> {
    match (mod_.source.site(), there.source.site()) {
        (Some(site), Some(other)) if site != other => Some(Some(site) == preferred),
        // An install adds its entry at the end, so the later one is newer.
        _ if mod_.source == there.source && mod_.id == there.id => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ModSource, ModType};

    fn entry(id: &str, source: ModSource, file: &str) -> InstalledMod {
        let host = match source {
            ModSource::CurseForge => "edge.forgecdn.net",
            _ => "cdn.modrinth.com",
        };
        InstalledMod::minimal(
            id.to_string(),
            source,
            format!("https://{host}/{id}/{file}"),
        )
    }

    fn left(mods: &[InstalledMod], preferred: Provider) -> Result<Vec<(String, String)>> {
        let mut mods = mods.to_vec();
        keep_one_per_file(&mut mods, Some(preferred))?;
        let names: Vec<_> = files_of(&mods)?.iter().map(FileInPack::to_string).collect();
        let ids = mods.into_iter().map(|mod_| mod_.id);
        Ok(ids.zip(names).collect())
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = |(id, name): &(&str, &str)| (id.to_string(), name.to_string());
        expected.iter().map(owned).collect()
    }

    #[test]
    fn a_mod_from_both_providers_stays_from_the_preferred_one() {
        let curseforge = entry("60089", ModSource::CurseForge, "MouseTweaks.jar");
        let modrinth = entry("aC3cM3Vq", ModSource::Modrinth, "mousetweaks.jar");
        let other = entry("sodium", ModSource::Modrinth, "sodium.jar");
        for mods in [
            [curseforge.clone(), other.clone(), modrinth.clone()],
            [modrinth, other, curseforge],
        ] {
            assert_eq!(
                left(&mods, Provider::Modrinth).unwrap(),
                pairs(&[("aC3cM3Vq", "mousetweaks.jar"), ("sodium", "sodium.jar")])
            );
            assert_eq!(
                left(&mods, Provider::CurseForge).unwrap(),
                pairs(&[("60089", "MouseTweaks.jar"), ("sodium", "sodium.jar")])
            );
        }
    }

    #[test]
    fn a_mod_listed_twice_from_one_provider_stays_once() {
        let twice = entry("sodium", ModSource::Modrinth, "sodium.jar");
        assert_eq!(
            left(&[twice.clone(), twice], Provider::Modrinth).unwrap(),
            pairs(&[("sodium", "sodium.jar")])
        );
    }

    #[test]
    fn two_mods_with_one_file_name_are_an_error() {
        let one = entry("one", ModSource::Modrinth, "mod.jar");
        let two = entry("two", ModSource::Modrinth, "mod.jar");
        let link = entry("one", ModSource::Online, "mod.jar");
        for other in [two, link] {
            let error = left(&[one.clone(), other], Provider::Modrinth).unwrap_err();
            assert_eq!(error.to_string(), "Duplicate download file name: mod.jar");
        }
    }

    #[test]
    fn a_mod_and_a_shader_may_have_one_file_name() {
        let mod_ = entry("one", ModSource::Modrinth, "same.zip");
        let mut shader = entry("two", ModSource::Modrinth, "same.zip");
        shader.mod_type = ModType::ShaderPack.into();
        assert_eq!(
            left(&[mod_, shader], Provider::Modrinth).unwrap(),
            pairs(&[("one", "same.zip"), ("two", "shaderpacks/same.zip")])
        );
    }
}
