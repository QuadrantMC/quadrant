//! The install choices the user made last, which the next install and search
//! start from.

use gpui::App;
use quadrant_core::{
    install_defaults::InstallChoices,
    models::{LocalModpack, ModLoader},
    settings::{self, Setting, Values},
};
use quadrant_host::QuadrantHost;

use crate::backend::Backend;

/// The choices saved by the last install or search.
pub(super) fn last_used(host: &QuadrantHost) -> InstallChoices {
    let values = host.config_values().unwrap_or_default();
    let read =
        |setting: &Setting<Option<String>>| setting.read(&values).filter(|value| !value.is_empty());
    InstallChoices {
        modpack: read(&settings::LAST_USED_MODPACK),
        version: read(&settings::LAST_USED_VERSION),
        loader: read(&settings::LAST_USED_LOADER).map(ModLoader::from),
    }
}

/// An install choice the user made, for the next install and search to start
/// from, as the desktop app's `lastUsed*` settings.
pub enum LastUsed<'a> {
    /// A modpack, with its version and its loader.
    Pack(&'a LocalModpack),
    Version(Option<&'a str>),
    Loader(Option<ModLoader>),
}

impl LastUsed<'_> {
    /// What to save. No choice is an empty string.
    fn values(self) -> Values {
        let (modpack, version, loader) = match self {
            Self::Pack(pack) => (
                Some(pack.name.clone()),
                Some(pack.version.clone()),
                Some(pack.mod_loader.to_string()),
            ),
            Self::Version(version) => (None, Some(version.unwrap_or_default().to_string()), None),
            Self::Loader(loader) => {
                let loader = loader.map(|loader| loader.to_string());
                (None, None, Some(loader.unwrap_or_default()))
            }
        };
        let mut values = Values::new();
        settings::LAST_USED_MODPACK.write(&mut values, modpack);
        settings::LAST_USED_VERSION.write(&mut values, version);
        settings::LAST_USED_LOADER.write(&mut values, loader);
        values
    }
}

pub fn remember(cx: &App, used: LastUsed) {
    let used = used.values();
    Backend::global(cx).run_logged(
        cx,
        "save the last install choices",
        move |host| async move { host.change_settings(|values| values.extend(used)) },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::search::logic::tests::modpack;

    #[test]
    fn the_next_install_starts_from_what_was_used_last() {
        let dir = tempfile::tempdir().unwrap();
        let (data, mc) = (dir.path().join("data"), dir.path().join("mc"));
        let host = crate::startup::build_host(Some(data), Some(mc), None, ["", "", ""]).unwrap();
        let after = |used: LastUsed| {
            host.change_settings(|values| values.extend(used.values()))
                .unwrap();
            last_used(&host)
        };
        let mut saved = InstallChoices {
            version: Some("1.21.1".into()),
            loader: Some(ModLoader::Fabric),
            modpack: Some("Alpha".into()),
        };
        let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        assert_eq!(after(LastUsed::Pack(&alpha)), saved);
        saved.version = Some("1.20.1".into());
        assert_eq!(after(LastUsed::Version(Some("1.20.1"))), saved);
        saved.version = None;
        assert_eq!(after(LastUsed::Version(None)), saved);
        saved.loader = Some(ModLoader::Quilt);
        assert_eq!(after(LastUsed::Loader(Some(ModLoader::Quilt))), saved);
        saved.loader = None;
        assert_eq!(after(LastUsed::Loader(None)), saved);
    }
}
