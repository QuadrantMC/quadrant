//! How the mods, the resource packs and the shaders of a modpack are named and
//! counted.

use gpui::{App, SharedString};
use quadrant_core::models::{ContentKind, InstalledMod};
use quadrant_host::KeptOut;

use super::installed_content::location_title;
use crate::{
    backend::Backend,
    i18n::{t, t_count},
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

/// Says that the player's own files are used in a game instead of the
/// modpack's.
pub fn kept_out(kept: &KeptOut) -> SharedString {
    let names: Vec<_> = kept.files.iter().map(|file| file.name.as_str()).collect();
    let values = [
        ("game", &*location_title(&kept.location)),
        ("names", &names.join(", ")),
    ];
    t_count("contentKeptOut", names.len(), &values)
}

/// Says which files of the modpack that was just applied to the game at
/// `location` aren't used there, if any.
pub fn tell_kept_out(modpack: &str, location: String, cx: &mut App) {
    let modpack = modpack.to_string();
    let task = Backend::global(cx).run(
        cx,
        |host| async move { host.content_kept_out(&modpack).await },
    );
    cx.spawn(async move |cx| match task.await {
        Ok(kept) => {
            if let Some(kept) = kept.iter().find(|it| it.location.id == location) {
                let text = kept_out(kept);
                cx.update(|cx| snackbar::present(cx, snackbar::warning(text)));
            }
        }
        Err(error) => log::warn!("Can't tell what the game has of its modpack: {error:#}"),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{ModSource, ModType};

    use super::*;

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
}
