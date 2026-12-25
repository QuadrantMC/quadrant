//! What the install page's pickers offer, and what they start at.

use std::sync::Arc;

use gpui::{Context, Entity, Window};
use gpui_component::select::{SearchableVec, SelectEvent};
use quadrant_core::{
    content::ContentLocation,
    install_defaults::{InstallChoices, install_defaults},
    models::{LocalModpack, ModType},
    providers::{MinecraftVersion, get_versions},
};
use quadrant_host::QuadrantHost;

use super::{
    LastUsed, ModInstallView, PickVersion,
    last_used::{last_used, remember},
};
use crate::{
    backend::Backend,
    i18n::{describe, t_with},
    loadable::Loadable,
    pages::{
        install_location::{self, initial_location},
        mod_ui::pack_label,
        search::logic::loader_options,
    },
    widgets::Choice,
};

/// What the pickers offer beside the modpacks.
pub(super) struct Choices {
    /// `None` when the list couldn't be read.
    versions: Option<Vec<String>>,
    saved: InstallChoices,
    locations: Vec<ContentLocation>,
}

impl Choices {
    async fn read(
        host: &QuadrantHost,
        mod_type: ModType,
        versions: impl Future<Output = anyhow::Result<Vec<MinecraftVersion>>>,
    ) -> Self {
        let (versions, locations) =
            futures::join!(versions, install_location::list_for(host, mod_type));
        let versions = versions
            .map(|versions| versions.into_iter().map(|each| each.version).collect())
            .inspect_err(|error| log::warn!("Couldn't list the Minecraft versions: {error:#}"));
        Self {
            versions: versions.ok(),
            saved: last_used(host),
            locations,
        }
    }
}

/// The versions the user already works with, to offer while the full list
/// can't be read: the last one picked, the applied modpack's, the others'.
fn known_versions(modpacks: &[Arc<LocalModpack>], saved: &InstallChoices) -> Vec<String> {
    let applied = modpacks.iter().filter(|modpack| modpack.is_applied);
    let packs = applied.chain(modpacks).map(|modpack| &modpack.version);
    // As in `install_defaults`: a pack without a version says "-".
    let packs = packs.filter(|version| !matches!(version.as_str(), "" | "-"));
    let mut versions = Vec::new();
    for version in saved.version.iter().chain(packs) {
        if !versions.contains(version) {
            versions.push(version.clone());
        }
    }
    versions
}

impl ModInstallView {
    pub(super) fn load_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.item.mod_type;
        let task = Backend::global(cx).run(cx, move |host| async move {
            Ok(Choices::read(&host, mod_type, get_versions()).await)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(choices) => this.choices = Some(choices),
                    Err(error) => this.pickers = Loadable::Failed(describe(error)),
                }
                this.offer(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Fills the pickers once everything they offer is read. After that only
    /// the modpacks to pick from follow a change, not what is picked.
    pub(super) fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let packs = self.packs.read(cx);
        let modpacks: Vec<_> = match packs.packs() {
            Loadable::Ready(_) => packs.listed().cloned().collect(),
            Loadable::Failed(error) if self.choices.is_some() => {
                self.pickers = Loadable::Failed(error.clone());
                return;
            }
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => return,
        };
        if let Some(choices) = self.choices.take() {
            let versions = choices
                .versions
                .unwrap_or_else(|| known_versions(&modpacks, &choices.saved));
            self.fill_pickers(&versions, &modpacks, &choices.saved, window, cx);
            self.fill_locations(choices.locations, &modpacks, window, cx);
            self.pickers = Loadable::Ready(());
            self.progress = self.download(cx).unwrap_or_default();
        } else if matches!(self.pickers, Loadable::Ready(())) {
            self.offer_modpacks(&modpacks, window, cx);
        }
    }

    /// Lists `modpacks` in their picker, which keeps the picked one while it
    /// is among them.
    fn offer_modpacks(
        &self,
        modpacks: &[Arc<LocalModpack>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modpack.update(cx, |select, cx| {
            let choices: Vec<_> = modpacks
                .iter()
                .map(|modpack| Choice::new(pack_label(modpack), modpack.name.clone()))
                .collect();
            select.set_items(SearchableVec::new(choices), window, cx);
        });
    }

    fn fill_pickers(
        &self,
        versions: &[String],
        modpacks: &[Arc<LocalModpack>],
        saved: &InstallChoices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = InstallChoices {
            modpack: self.explicit_target.clone(),
            ..InstallChoices::default()
        };
        let targets = install_defaults(
            self.item.mod_type,
            modpacks.iter().map(Arc::as_ref),
            versions,
            &asked,
            saved,
        );
        let mut version_choices: Vec<_> = versions
            .iter()
            .map(|version| Choice::new(version.clone(), version.clone()))
            .collect();
        if !targets.version.is_empty() && !versions.contains(&targets.version) {
            version_choices.insert(
                0,
                Choice::new(targets.version.clone(), targets.version.clone()),
            );
        }
        self.version.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(version_choices), window, cx);
            select.set_selected_value(&targets.version, window, cx);
        });
        let mut loaders = loader_options(self.item.source.site().as_slice());
        if !loaders.contains(&targets.loader) {
            loaders.insert(0, targets.loader);
        }
        self.loader.update(cx, |select, cx| {
            let choices: Vec<_> = loaders
                .into_iter()
                .map(|loader| Choice::new(loader.to_string(), loader))
                .collect();
            select.set_items(SearchableVec::new(choices), window, cx);
            select.set_selected_value(&targets.loader, window, cx);
        });
        self.offer_modpacks(modpacks, window, cx);
        if let Some(name) = &targets.modpack {
            self.modpack
                .update(cx, |select, cx| select.set_selected_value(name, window, cx));
        }
    }

    /// Offers the content locations a pack can go to. Following the target
    /// modpack is a choice only when the opener named one that exists.
    fn fill_locations(
        &self,
        locations: Vec<ContentLocation>,
        modpacks: &[Arc<LocalModpack>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .explicit_target
            .as_deref()
            .filter(|name| modpacks.iter().any(|modpack| &modpack.name == name));
        let selected = initial_location(
            &locations,
            target.is_some(),
            self.opener_location.as_deref(),
        );
        let automatic =
            target.map(|name| t_with("installedContentInstallAutomatic", &[("modpack", name)]));
        self.install_to.update(cx, |picker, cx| {
            picker.set_locations(locations, automatic, selected, window, cx)
        });
    }

    /// Picking a modpack adopts its version and loader, and remembers all
    /// three.
    pub(super) fn modpack_picked(
        &mut self,
        _: &Entity<PickVersion>,
        event: &SelectEvent<SearchableVec<Choice<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(name)) = event else {
            return;
        };
        let Some(modpack) = self.packs.read(cx).named(name).cloned() else {
            return;
        };
        self.version.update(cx, |select, cx| {
            select.set_selected_value(&modpack.version, window, cx)
        });
        self.loader.update(cx, |select, cx| {
            select.set_selected_value(&modpack.mod_loader, window, cx)
        });
        remember(cx, LastUsed::Pack(&modpack));
        self.progress = self.download(cx).unwrap_or_default();
        cx.notify();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use quadrant_core::{
        install::FileChoice,
        models::{ModLoader, ModSource},
        modpacks::FREE_MODPACK,
    };

    use super::*;
    use crate::{
        installs::{ModOp, Progress},
        local_packs::LocalPacks,
        ops::InFlight,
        pages::{
            mod_install::{OpenInstall, tests::opened},
            search::logic::tests::{modpack, result},
        },
        test_app,
    };

    /// [`modpack`]s as the store hands them out.
    fn packs<const N: usize>(modpacks: [LocalModpack; N]) -> Vec<Arc<LocalModpack>> {
        modpacks.map(Arc::new).to_vec()
    }

    /// Fills the pickers with what can be read without a connection, once the
    /// modpacks are.
    pub fn offer_offline(
        view: &mut ModInstallView,
        window: &mut Window,
        cx: &mut Context<ModInstallView>,
    ) {
        let host = Backend::global(cx).host();
        let offline = async { Err(anyhow::anyhow!("offline")) };
        let read = Choices::read(&host, view.item.mod_type, offline);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        view.choices = Some(runtime.block_on(read));
        view.offer(window, cx);
    }

    #[test]
    fn the_versions_in_use_stand_in_for_the_full_list() {
        let mut packs = packs([
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
            modpack("Gamma", "1.21.1", ModLoader::Fabric),
        ]);
        Arc::make_mut(&mut packs[1]).is_applied = true;
        let mut saved = InstallChoices::default();
        assert_eq!(known_versions(&packs, &saved), ["1.20.1", "1.21.1"]);
        saved.version = Some("1.19.4".into());
        assert_eq!(
            known_versions(&packs, &saved),
            ["1.19.4", "1.20.1", "1.21.1"]
        );
    }

    #[test]
    fn a_modpack_without_a_version_offers_none() {
        let packs = packs([
            modpack("free", "-", ModLoader::Unknown),
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
        ]);
        assert_eq!(
            known_versions(&packs, &InstallChoices::default()),
            ["1.21.1"]
        );
    }

    #[gpui::test]
    fn a_version_list_that_fails_leaves_the_install_possible(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (data, mc) = (dir.path().join("data"), dir.path().join("mc"));
        let host = crate::startup::build_host(Some(data), Some(mc), None, ["", "", ""]).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let packs = [("Alpha", "1.21.1"), ("Beta", "1.20.1")];
        for (name, version) in packs {
            runtime
                .block_on(host.create_modpack(name.into(), version.into(), ModLoader::Fabric))
                .unwrap();
        }
        for mod_type in [ModType::ShaderPack, ModType::Mod] {
            let mut item = result("Sodium", ModSource::Online, 0, "");
            item.mod_type = mod_type;
            let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
                ModInstallView::new(opened(item), window, cx)
            });
            test_app::wait_for(&mut cx, "the modpacks", |cx| {
                view.read_with(cx, |view, cx| view.packs.read(cx).named("Beta").is_some())
            });
            view.update_in(&mut cx, |view, window, cx| {
                offer_offline(view, window, cx);
                assert!(view.request(cx).is_some(), "a version is offered");
                if mod_type != ModType::Mod {
                    return;
                }
                for (name, version) in packs {
                    let (picker, name) = (view.modpack.clone(), name.to_string());
                    picker.update(cx, |picker, cx| {
                        picker.set_selected_value(&name, window, cx);
                    });
                    view.modpack_picked(&picker, &SelectEvent::Confirm(Some(name)), window, cx);
                    let request = view.request(cx).expect("the modpack's version is offered");
                    let FileChoice::Newest { minecraft, .. } = request.file else {
                        panic!("no link names a file");
                    };
                    assert_eq!(minecraft, version);
                }
            });
        }
    }

    #[gpui::test]
    fn a_mod_goes_into_a_second_modpack_while_the_first_waits(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let into_alpha = OpenInstall {
            target: Some("Alpha".into()),
            ..opened(result("Sodium", ModSource::Online, 0, ""))
        };
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(into_alpha, window, cx)
        });
        cx.update(|_, cx| {
            let packs = ["Alpha", "Beta"].map(|name| modpack(name, "1.21.1", ModLoader::Fabric));
            LocalPacks::global(cx).update(cx, |all, cx| all.found(Ok(packs.to_vec()), cx));
        });
        view.update_in(&mut cx, |view, window, cx| {
            offer_offline(view, window, cx);
            view.install(cx);
            view.progress.download = 40;
            let (picker, beta) = (view.modpack.clone(), "Beta".to_string());
            picker.update(cx, |picker, cx| {
                picker.set_selected_value(&beta, window, cx);
            });
            view.modpack_picked(&picker, &SelectEvent::Confirm(Some(beta)), window, cx);
            assert!(!view.installing(cx));
            assert_eq!(view.progress, Progress::default());
            view.install(cx);
            assert!(view.installing(cx));
            let running: Vec<_> = InFlight::<ModOp>::global(cx)
                .read(cx)
                .iter()
                .filter_map(|op| match op {
                    ModOp::Install(request) => request.modpack.clone(),
                    _ => None,
                })
                .collect();
            assert_eq!(running, ["Alpha", "Beta"]);
        });
    }

    #[gpui::test]
    fn the_scratch_modpack_is_not_offered(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let sodium = result("Sodium", ModSource::Online, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            let mut scratch = modpack(FREE_MODPACK, "1.21.1", ModLoader::Unknown);
            scratch.is_applied = true;
            LocalPacks::global(cx).update(cx, |packs, cx| packs.found(Ok(vec![scratch]), cx));
            ModInstallView::new(opened(sodium), window, cx)
        });
        test_app::wait_for(&mut cx, "the install page's pickers", |cx| {
            view.read_with(cx, |view, _| view.offers())
        });
        assert!(view.read_with(&cx, |view, cx| view.request(cx).is_none()));
        view.update_in(&mut cx, |view, window, cx| {
            view.modpack.update(cx, |select, cx| {
                select.set_selected_value(&FREE_MODPACK.to_string(), window, cx);
                assert_eq!(select.selected_value(), None);
            });
        });
    }
}
