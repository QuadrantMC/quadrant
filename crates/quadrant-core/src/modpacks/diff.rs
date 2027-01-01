//! What is different between two modpacks, or between one modpack now and what
//! it was before.

use crate::models::{InstalledMod, LocalModpack, ModLoader, stated_version};
use serde::Serialize;

/// What two modpacks are compared by. `off` says which of `mods` are off.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub version: &'a str,
    pub mod_loader: ModLoader,
    pub mods: &'a [InstalledMod],
    pub off: &'a dyn Fn(&InstalledMod) -> bool,
}

/// A value that isn't the same on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Changed<T> {
    pub from: T,
    pub to: T,
}

/// A mod, resource pack or shader that both sides have.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedMod {
    pub from: InstalledMod,
    pub to: InstalledMod,
    /// Whether the files differ. The versions of both can read the same.
    pub other_file: bool,
    /// Whether it is off, where that differs.
    pub is_off: Option<Changed<bool>>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackDiff {
    pub version: Option<Changed<String>>,
    pub mod_loader: Option<Changed<ModLoader>>,
    pub added: Vec<InstalledMod>,
    pub removed: Vec<InstalledMod>,
    pub changed: Vec<ChangedMod>,
    /// How many are the same on both sides.
    pub same: usize,
}

impl PackDiff {
    pub fn is_empty(&self) -> bool {
        self.version.is_none()
            && self.mod_loader.is_none()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
    }
}

/// What makes `to` of `from`. A mod is the same one when its provider and id
/// are, or else when the other provider has it too. All lists are by name.
pub fn diff(from: Side<'_>, to: Side<'_>) -> PackDiff {
    let mut left: Vec<&InstalledMod> = from.mods.iter().collect();
    let mut partners: Vec<Option<&InstalledMod>> = vec![None; to.mods.len()];
    // Exact matches first, so that no twin takes the partner of another entry.
    for is_it in [is_same_entry, InstalledMod::is_same_mod] {
        for (entry, partner) in to.mods.iter().zip(&mut partners) {
            if partner.is_none()
                && let Some(at) = left.iter().position(|old| is_it(old, entry))
            {
                *partner = Some(left.remove(at));
            }
        }
    }

    let mut diff = PackDiff {
        version: changed(
            stated_version(from.version).unwrap_or_default().to_string(),
            stated_version(to.version).unwrap_or_default().to_string(),
        ),
        mod_loader: changed(from.mod_loader, to.mod_loader),
        removed: left.into_iter().cloned().collect(),
        ..PackDiff::default()
    };
    for (entry, partner) in to.mods.iter().zip(partners) {
        let Some(old) = partner else {
            diff.added.push(entry.clone());
            continue;
        };
        let other_file = !is_same_file(old, entry);
        let is_off = changed((from.off)(old), (to.off)(entry));
        if other_file || is_off.is_some() {
            diff.changed.push(ChangedMod {
                from: old.clone(),
                to: entry.clone(),
                other_file,
                is_off,
            });
        } else {
            diff.same += 1;
        }
    }
    diff.added.sort_by_key(sort_key);
    diff.removed.sort_by_key(sort_key);
    diff.changed.sort_by_key(|entry| sort_key(&entry.to));
    diff
}

/// What makes the modpack `to` of `from`.
pub fn diff_modpacks(from: &LocalModpack, to: &LocalModpack) -> PackDiff {
    diff(
        Side {
            version: &from.version,
            mod_loader: from.mod_loader,
            mods: &from.mods,
            off: &|entry| from.state_of(entry).is_off,
        },
        Side {
            version: &to.version,
            mod_loader: to.mod_loader,
            mods: &to.mods,
            off: &|entry| to.state_of(entry).is_off,
        },
    )
}

fn changed<T: PartialEq>(from: T, to: T) -> Option<Changed<T>> {
    (from != to).then_some(Changed { from, to })
}

fn is_same_entry(one: &InstalledMod, two: &InstalledMod) -> bool {
    one.id == two.id && one.source == two.source
}

/// Entries of older versions have no hash, and then it goes by the address.
fn is_same_file(one: &InstalledMod, two: &InstalledMod) -> bool {
    match (&one.sha512, &two.sha512) {
        (Some(one), Some(two)) => one.eq_ignore_ascii_case(two),
        _ => one.download_url == two.download_url,
    }
}

fn sort_key(entry: &InstalledMod) -> (String, String) {
    (entry.name.to_lowercase(), entry.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModSource;

    fn entry(source: ModSource, id: &str, file: &str) -> InstalledMod {
        InstalledMod {
            name: id.to_string(),
            ..InstalledMod::minimal(
                id.to_string(),
                source,
                format!("https://example.invalid/{file}"),
            )
        }
    }

    fn side<'a>(mods: &'a [InstalledMod], off: &'a dyn Fn(&InstalledMod) -> bool) -> Side<'a> {
        Side {
            version: "1.21.1",
            mod_loader: ModLoader::Fabric,
            mods,
            off,
        }
    }

    const ON: &dyn Fn(&InstalledMod) -> bool = &|_| false;

    fn ids(mods: &[InstalledMod]) -> Vec<&str> {
        mods.iter().map(|entry| entry.id.as_str()).collect()
    }

    #[test]
    fn a_pack_is_like_itself_in_any_order() {
        let a = entry(ModSource::Modrinth, "a", "a.jar");
        let b = entry(ModSource::Modrinth, "b", "b.jar");
        let found = diff(side(&[a.clone(), b.clone()], ON), side(&[b, a], ON));
        assert!(found.is_empty());
        assert_eq!(found.same, 2);
    }

    #[test]
    fn says_what_came_went_and_changed() {
        let from = [
            entry(ModSource::Modrinth, "updated", "1.jar"),
            entry(ModSource::Modrinth, "gone", "gone.jar"),
        ];
        let to = [
            entry(ModSource::Modrinth, "new-b", "b.jar"),
            entry(ModSource::Modrinth, "updated", "2.jar"),
            entry(ModSource::Modrinth, "New-a", "a.jar"),
        ];
        let found = diff(side(&from, ON), side(&to, ON));
        assert_eq!(ids(&found.added), ["New-a", "new-b"]);
        assert_eq!(ids(&found.removed), ["gone"]);
        assert_eq!(found.changed.len(), 1);
        assert!(found.changed[0].other_file);
        assert_eq!(found.changed[0].is_off, None);
    }

    #[test]
    fn turning_a_mod_off_is_a_change_of_it() {
        let mods = [entry(ModSource::Modrinth, "a", "a.jar")];
        let found = diff(side(&mods, ON), side(&mods, &|_| true));
        assert!(!found.changed[0].other_file);
        let off = Changed {
            from: false,
            to: true,
        };
        assert_eq!(found.changed[0].is_off, Some(off));
    }

    #[test]
    fn the_same_file_from_another_address_is_no_change() {
        let hashed = |file: &str| InstalledMod {
            sha512: Some("ab".to_string()),
            ..entry(ModSource::Modrinth, "a", file)
        };
        let found = diff(
            side(&[hashed("old/a.jar")], ON),
            side(&[hashed("a.jar")], ON),
        );
        assert!(found.is_empty());
    }

    #[test]
    fn a_mod_moved_to_the_other_provider_stays_one_mod() {
        let twin = |source, id: &str| InstalledMod {
            slug: "sodium".to_string(),
            ..entry(source, id, id)
        };
        let from = [twin(ModSource::CurseForge, "1")];
        let to = [twin(ModSource::Modrinth, "AA")];
        let found = diff(side(&from, ON), side(&to, ON));
        assert!(found.added.is_empty() && found.removed.is_empty());
        assert_eq!(found.changed.len(), 1);
    }

    #[test]
    fn a_pack_without_a_version_has_an_empty_one() {
        let none = Side {
            version: "-",
            ..side(&[], ON)
        };
        let found = diff(none, side(&[], ON));
        assert_eq!(found.version.unwrap().from, "");
    }
}
