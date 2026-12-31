//! How the mods, the resource packs and the shaders of a modpack are named and
//! counted.

use gpui::{App, SharedString};
use quadrant_core::{
    game_dir::AbsentContent,
    models::{ContentKind, FileInPack, InstalledMod, LocalModpack},
};
use quadrant_host::AbsentIn;

use super::installed_content::location_title;
use crate::{
    backend::Backend,
    i18n::{describe, t, t_count, t_with},
    snackbar,
};

/// What `entry` is, where it isn't a mod.
pub fn kind_of(entry: &InstalledMod) -> Option<ContentKind> {
    ContentKind::of(entry.content_type())
}

/// Whether not all of these are mods.
pub fn has_packs(entries: &[InstalledMod]) -> bool {
    entries.iter().any(|entry| kind_of(entry).is_some())
}

/// [`has_packs`] of a modpack, with what is only in its folder.
pub fn holds_packs(pack: &LocalModpack) -> bool {
    let mut unlisted = pack.unlisted.iter();
    has_packs(&pack.mods) || unlisted.any(|file| ContentKind::of(file.mod_type).is_some())
}

/// The kinds of a modpack's files in the order they are listed in.
pub fn kinds() -> impl Iterator<Item = Option<ContentKind>> {
    std::iter::once(None).chain(ContentKind::ALL.map(Some))
}

/// Where `kind` is in [`kinds`].
pub fn place_of(kind: Option<ContentKind>) -> usize {
    kinds().position(|it| it == kind).unwrap_or_default()
}

/// "Resource pack" or "Shader".
pub fn kind_name(kind: ContentKind) -> SharedString {
    t(match kind {
        ContentKind::ResourcePack => "packKindResourcePack",
        ContentKind::ShaderPack => "packKindShader",
    })
}

/// What stands over the files of `kind`.
pub fn heading(kind: Option<ContentKind>) -> SharedString {
    t(match kind {
        None => "contentMods",
        Some(ContentKind::ResourcePack) => "contentResourcePacks",
        Some(ContentKind::ShaderPack) => "contentShaders",
    })
}

/// "12 mods", or "12 mods · 2 resource packs · 1 shader" with those that
/// there are.
pub fn counts(entries: &[InstalledMod]) -> String {
    let counted = kinds().filter_map(|kind| {
        let key = match kind {
            None => "packMods",
            Some(ContentKind::ResourcePack) => "packResourcePacks",
            Some(ContentKind::ShaderPack) => "packShaders",
        };
        let count = entries.iter().filter(|it| kind_of(it) == kind).count();
        (count > 0 || (kind.is_none() && entries.is_empty())).then(|| t_count(key, count, &[]))
    });
    counted.collect::<Vec<_>>().join(" · ")
}

/// Says which files of the modpack aren't used in a game, since the player's own
/// are or since they couldn't be put there.
pub fn absent(absent: &AbsentIn) -> SharedString {
    let game = location_title(&absent.location);
    let names = |files: &[FileInPack]| {
        let names: Vec<_> = files.iter().map(|file| file.name.as_str()).collect();
        names.join(", ")
    };
    let AbsentContent { kept_out, missing } = &absent.content;
    let mut said = Vec::new();
    if !kept_out.is_empty() {
        let values = [("game", &*game), ("names", &names(kept_out))];
        said.push(t_count("contentKeptOut", kept_out.len(), &values));
    }
    if !missing.is_empty() {
        let values = [("game", &*game), ("names", &names(missing))];
        said.push(t_with("contentMissing", &values));
    }
    said.join(" ").into()
}

/// Says which files of the modpack that was just applied to the game at
/// `location` aren't used there, if any.
pub fn tell_absent(modpack: &str, location: String, cx: &mut App) {
    let modpack = modpack.to_string();
    let task = Backend::global(cx).run(
        cx,
        |host| async move { host.absent_content(&modpack).await },
    );
    cx.spawn(async move |cx| {
        let text = match task.await {
            Ok(all) => match all.iter().find(|it| it.location.id == location) {
                Some(it) => absent(it),
                None => return,
            },
            Err(error) => {
                log::warn!("Can't tell what the game has of its modpack: {error:#}");
                describe(error)
            }
        };
        cx.update(|cx| snackbar::present(cx, snackbar::warning(text)));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{ModLoader, ModSource, ModType, UnlistedFile};

    use super::*;
    use crate::pages::search::logic::tests::modpack;

    #[test]
    fn only_what_a_modpack_has_is_counted() {
        let entries = |types: &[ModType]| -> Vec<_> {
            let types = types.iter().enumerate();
            types
                .map(|(n, mod_type)| InstalledMod {
                    mod_type: (*mod_type).into(),
                    ..InstalledMod::minimal(n.to_string(), ModSource::Modrinth, String::new())
                })
                .collect()
        };
        use ModType::{Mod, ResourcePack, ShaderPack, Unknown};
        assert_eq!(counts(&[]), "0 mods");
        assert_eq!(counts(&entries(&[Mod, Unknown])), "2 mods");
        assert_eq!(
            counts(&entries(&[ShaderPack, Mod, ResourcePack, ResourcePack])),
            "1 mod · 2 resource packs · 1 shader"
        );
        assert_eq!(counts(&entries(&[ResourcePack])), "1 resource pack");
    }

    #[test]
    fn a_pack_nobody_listed_counts_as_one() {
        let mut pack = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        assert!(!holds_packs(&pack));
        pack.unlisted.push(UnlistedFile {
            name: "resourcepacks/Look.zip".into(),
            mod_type: ModType::ResourcePack,
            is_off: false,
        });
        assert!(holds_packs(&pack));
    }
}
