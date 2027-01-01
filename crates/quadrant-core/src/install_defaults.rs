//! What a mod or pack is installed for when nobody said, or only said a part
//! of it.

use crate::models::{LocalModpack, ModLoader, ModType, stated_version};

/// What someone asked for, or used last. `None` where they made no choice.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallChoices {
    pub modpack: Option<String>,
    pub version: Option<String>,
    pub loader: Option<ModLoader>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstallDefaults {
    pub modpack: Option<String>,
    /// Empty when there is no version to choose from.
    pub version: String,
    pub loader: ModLoader,
}

/// Fills in what `asked` leaves open.
///
/// A mod goes into the last used modpack, else the applied one, else the
/// first; a pack only where it was asked to go. Names of modpacks that are
/// gone are ignored. The modpack then decides the version and the loader
/// before the last used ones do, so that a file never lands in a modpack it
/// can't run in. `versions` is newest first.
pub fn install_defaults<'a>(
    mod_type: ModType,
    modpacks: impl IntoIterator<Item = &'a LocalModpack>,
    versions: &[String],
    asked: &InstallChoices,
    last_used: &InstallChoices,
) -> InstallDefaults {
    let modpacks: Vec<_> = modpacks.into_iter().collect();
    let named = |name: &Option<String>| {
        let name = name.as_deref()?;
        modpacks.iter().find(|modpack| modpack.name == name)
    };
    let modpack = named(&asked.modpack).or_else(|| {
        if mod_type != ModType::Mod {
            return None;
        }
        named(&last_used.modpack)
            .or_else(|| modpacks.iter().find(|modpack| modpack.is_applied))
            .or_else(|| modpacks.first())
    });
    let known = |loader: &ModLoader| *loader != ModLoader::Unknown;
    let version = asked
        .version
        .as_deref()
        .or_else(|| modpack.and_then(|modpack| stated_version(&modpack.version)))
        .or_else(|| {
            last_used
                .version
                .as_deref()
                .filter(|last| versions.iter().any(|version| version == last))
        })
        .or_else(|| versions.first().map(String::as_str));
    let loader = asked
        .loader
        .or_else(|| modpack.map(|modpack| modpack.mod_loader).filter(known))
        .or_else(|| last_used.loader.filter(known));
    InstallDefaults {
        modpack: modpack.map(|modpack| modpack.name.clone()),
        version: version.unwrap_or_default().to_string(),
        loader: loader.unwrap_or(ModLoader::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modpack(name: &str, version: &str, mod_loader: ModLoader) -> LocalModpack {
        LocalModpack {
            name: name.to_string(),
            version: version.to_string(),
            mod_loader,
            mods: Vec::new(),
            unknown_mods: false,
            unlisted: Vec::new(),
            is_applied: false,
            last_synced: 0,
            modpack_id: None,
            manifest_error: None,
            mod_states: Vec::new(),
            server: None,
            notes: Default::default(),
        }
    }

    fn choices(
        modpack: Option<&str>,
        version: Option<&str>,
        loader: Option<ModLoader>,
    ) -> InstallChoices {
        InstallChoices {
            modpack: modpack.map(str::to_string),
            version: version.map(str::to_string),
            loader,
        }
    }

    fn target(modpack: Option<&str>, version: &str, loader: ModLoader) -> InstallDefaults {
        InstallDefaults {
            modpack: modpack.map(str::to_string),
            version: version.to_string(),
            loader,
        }
    }

    fn versions() -> Vec<String> {
        ["1.21.1", "1.20.1"].map(str::to_string).to_vec()
    }

    fn of_a_mod(
        packs: &[LocalModpack],
        asked: &InstallChoices,
        last_used: &InstallChoices,
    ) -> InstallDefaults {
        install_defaults(ModType::Mod, packs, &versions(), asked, last_used)
    }

    #[test]
    fn what_was_asked_for_wins() {
        let packs = [
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
        ];
        let last_used = choices(Some("Alpha"), Some("1.21.1"), Some(ModLoader::Quilt));
        assert_eq!(
            of_a_mod(&packs, &choices(Some("Beta"), None, None), &last_used),
            target(Some("Beta"), "1.20.1", ModLoader::Forge)
        );
        let everything = choices(Some("Beta"), Some("1.21"), Some(ModLoader::NeoForge));
        assert_eq!(
            of_a_mod(&packs, &everything, &last_used),
            target(Some("Beta"), "1.21", ModLoader::NeoForge)
        );
    }

    #[test]
    fn a_mod_goes_to_the_last_used_then_the_applied_then_the_first_modpack() {
        let mut packs = [
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
        ];
        let nothing = InstallChoices::default();
        let gone = choices(Some("Gone"), None, None);
        let alpha = target(Some("Alpha"), "1.21.1", ModLoader::Fabric);
        let beta = target(Some("Beta"), "1.20.1", ModLoader::Forge);
        assert_eq!(of_a_mod(&packs, &nothing, &gone), alpha);
        packs[1].is_applied = true;
        assert_eq!(of_a_mod(&packs, &gone, &gone), beta);
        assert_eq!(
            of_a_mod(&packs, &nothing, &choices(Some("Alpha"), None, None)),
            alpha
        );
    }

    #[test]
    fn a_modpack_nobody_named_still_decides_the_version_and_the_loader() {
        let packs = [modpack("Alpha", "1.20.1", ModLoader::Fabric)];
        let last_used = choices(Some("Alpha"), Some("1.21.1"), Some(ModLoader::Forge));
        assert_eq!(
            of_a_mod(&packs, &InstallChoices::default(), &last_used),
            target(Some("Alpha"), "1.20.1", ModLoader::Fabric)
        );
    }

    #[test]
    fn a_folder_without_a_manifest_decides_nothing() {
        let packs = [modpack("Folder", "-", ModLoader::Unknown)];
        let last_used = choices(None, Some("1.20.1"), Some(ModLoader::Forge));
        assert_eq!(
            of_a_mod(&packs, &InstallChoices::default(), &last_used),
            target(Some("Folder"), "1.20.1", ModLoader::Forge)
        );
    }

    #[test]
    fn a_pack_goes_only_where_it_was_asked_to_go() {
        let mut packs = [modpack("Alpha", "1.20.1", ModLoader::Fabric)];
        packs[0].is_applied = true;
        let of_a_pack = |last_used: &InstallChoices| {
            let nothing = InstallChoices::default();
            install_defaults(
                ModType::ShaderPack,
                &packs,
                &versions(),
                &nothing,
                last_used,
            )
        };
        assert_eq!(
            of_a_pack(&choices(
                Some("Alpha"),
                Some("1.20.1"),
                Some(ModLoader::Forge)
            )),
            target(None, "1.20.1", ModLoader::Forge)
        );
        assert_eq!(
            of_a_pack(&choices(None, Some("0.0.1"), None)),
            target(None, "1.21.1", ModLoader::Unknown)
        );
    }

    #[test]
    fn without_modpacks_and_versions_nothing_is_proposed() {
        let nothing = InstallChoices::default();
        assert_eq!(
            install_defaults(ModType::Mod, &[], &[], &nothing, &nothing),
            target(None, "", ModLoader::Unknown)
        );
    }
}
