//! What the install page's pickers offer, and what they start at.

use std::sync::Arc;

use gpui::{App, Context, Entity, Window};
use gpui_component::select::{SearchableVec, SelectEvent};
use quadrant_core::{
    content::ContentLocation,
    install_defaults::{InstallChoices, install_defaults},
    models::{LocalModpack, ModLoader, ModType, stated_version},
};
use quadrant_host::QuadrantHost;

use super::{
    LastUsed, ModInstallView, PickPlace, PickVersion,
    last_used::{last_used, remember},
};
use crate::{
    backend::Backend,
    i18n::describe,
    loadable::Loadable,
    pages::{
        install_location::{self, Place, initial_place, is_pack},
        mod_ui::pack_label,
        search::logic::loader_options,
    },
    widgets::Choice,
};

/// What the pickers offer beside the modpacks and the versions.
pub(super) struct Choices {
    saved: InstallChoices,
    locations: Vec<ContentLocation>,
}

impl Choices {
    fn read(host: &QuadrantHost, mod_type: ModType) -> Self {
        Self {
            saved: last_used(host),
            locations: install_location::list_for(host, mod_type),
        }
    }
}

/// The versions the user already works with, to offer while the full list
/// can't be read: the last one picked, the applied modpack's, the others'.
fn known_versions(modpacks: &[Arc<LocalModpack>], saved: &InstallChoices) -> Vec<String> {
    let applied = modpacks.iter().filter(|modpack| modpack.is_applied);
    let packs = applied.chain(modpacks).map(|modpack| &modpack.version);
    let mut versions: Vec<String> = Vec::new();
    let used = saved.version.iter().chain(packs);
    for version in used.filter_map(|version| stated_version(version)) {
        if !versions.iter().any(|known| known == version) {
            versions.push(version.to_string());
        }
    }
    versions
}

impl ModInstallView {
    /// Reads what the pickers offer. On a page whose pickers are filled, only
    /// the locations follow it.
    pub(super) fn load_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.item.mod_type;
        let task =
            Backend::global(cx).run(
                cx,
                move |host| async move { Ok(Choices::read(&host, mod_type)) },
            );
        self.reading = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(choices) => this.choices = Some(choices),
                    Err(error) => this.pickers = Loadable::Failed(describe(error)),
                }
                this.offer(window, cx);
                cx.notify();
            });
        });
    }

    /// Fills the pickers once everything they offer is read. After that only
    /// the modpacks and the locations to pick from follow a change, not what is
    /// picked.
    pub(super) fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_filled = matches!(self.pickers, Loadable::Ready(()));
        let packs = self.packs.read(cx);
        let modpacks: Vec<_> = match packs.packs() {
            Loadable::Ready(_) => packs.listed().cloned().collect(),
            Loadable::Failed(error) if self.choices.is_some() && !is_filled => {
                self.pickers = Loadable::Failed(error.clone());
                return;
            }
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => return,
        };
        if is_filled {
            if let Some(choices) = self.choices.take() {
                self.locations = choices.locations;
            }
            return self.offer_modpacks(&modpacks, window, cx);
        }
        let versions = match self.versions.read(cx).list() {
            Loadable::Ready(versions) => Some(versions.clone()),
            Loadable::Failed(_) => None,
            Loadable::Idle | Loadable::Loading => return,
        };
        let Some(choices) = self.choices.take() else {
            return;
        };
        let versions = versions.unwrap_or_else(|| known_versions(&modpacks, &choices.saved));
        self.locations = choices.locations;
        self.fill_pickers(&versions, &modpacks, &choices.saved, window, cx);
        self.pickers = Loadable::Ready(());
        self.target_changed(cx);
        self.progress = self.download(cx).unwrap_or_default();
    }

    /// Offers the full list of versions in place of the known ones, which
    /// leaves the picked one as it is.
    pub(super) fn versions_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.pickers, Loadable::Ready(())) {
            return self.offer(window, cx);
        }
        if let Loadable::Ready(versions) = self.versions.read(cx).list() {
            let versions = versions.clone();
            let picked = self.version.read(cx).selected_value().cloned();
            let picked = picked.or_else(|| versions.first().cloned());
            self.offer_versions(&versions, &picked.unwrap_or_default(), window, cx);
        }
    }

    /// Lists `versions` in their picker with `picked`, which may be one they
    /// lack.
    fn offer_versions(
        &self,
        versions: &[String],
        picked: &String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let missing = (!picked.is_empty() && !versions.contains(picked)).then_some(picked);
        let choices: Vec<_> = missing
            .into_iter()
            .chain(versions)
            .map(|version| Choice::new(version.clone(), version.clone()))
            .collect();
        self.version.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(choices), window, cx);
            select.set_selected_value(picked, window, cx);
        });
    }

    /// Lists the loaders of the mod's provider with `picked`, which may be one
    /// it lacks.
    pub(super) fn offer_loaders(
        &self,
        picked: ModLoader,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut loaders = loader_options(self.item.source.site().as_slice());
        if !loaders.contains(&picked) {
            loaders.insert(0, picked);
        }
        self.loader.update(cx, |select, cx| {
            let choices: Vec<_> = loaders
                .into_iter()
                .map(|loader| Choice::new(loader.to_string(), loader))
                .collect();
            select.set_items(SearchableVec::new(choices), window, cx);
            select.set_selected_value(&picked, window, cx);
        });
    }

    /// Lists `modpacks` in their picker and among the places for a pack. Both
    /// keep the picked one while it is among them.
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
        self.offer_places(window, cx);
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
        self.offer_versions(versions, &targets.version, window, cx);
        self.offer_loaders(targets.loader, window, cx);
        self.offer_modpacks(modpacks, window, cx);
        if let Some(name) = &targets.modpack {
            self.modpack
                .update(cx, |select, cx| select.set_selected_value(name, window, cx));
        }
    }

    fn places(&self, cx: &App) -> Vec<Choice<Place>> {
        if !is_pack(self.item.mod_type) {
            return Vec::new();
        }
        let modpacks = self.packs.read(cx).listed().map(Arc::as_ref);
        install_location::places(modpacks, &self.locations)
    }

    /// Whether the user has to say where a resource pack or shader goes.
    pub(super) fn has_places(&self, cx: &App) -> bool {
        install_location::is_choice(&self.places(cx))
    }

    /// Offers the places a resource pack or shader can go to.
    fn offer_places(&self, window: &mut Window, cx: &mut Context<Self>) {
        let places = self.places(cx);
        let picked = self.picked_place.clone();
        let picked = picked.filter(|it| places.iter().any(|place| place.value == *it));
        let picked = picked.or_else(|| {
            let location = self.opener_location.as_deref();
            initial_place(&places, self.explicit_target.as_deref(), location)
        });
        self.install_to.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(places), window, cx);
            match &picked {
                Some(place) => select.set_selected_value(place, window, cx),
                None => select.set_selected_index(None, window, cx),
            }
        });
    }

    pub(super) fn place_picked(
        &mut self,
        _: &Entity<PickPlace>,
        event: &SelectEvent<SearchableVec<Choice<Place>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(Some(place)) = event else {
            return;
        };
        self.picked_place = Some(place.clone());
        match place {
            Place::Modpack(name) => self.install_for(name, window, cx),
            Place::Location(_) => self.goes_elsewhere(cx),
        }
    }

    pub(super) fn modpack_picked(
        &mut self,
        _: &Entity<PickVersion>,
        event: &SelectEvent<SearchableVec<Choice<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SelectEvent::Confirm(Some(name)) = event {
            self.install_for(name, window, cx);
        }
    }

    /// Adopts the version and the loader of the picked modpack as far as it has
    /// them, and remembers all three.
    fn install_for(&mut self, modpack: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modpack) = self.packs.read(cx).named(modpack).cloned() else {
            return;
        };
        if stated_version(&modpack.version).is_some() {
            let versions = match self.versions.read(cx).list() {
                Loadable::Ready(versions) => versions.clone(),
                Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => {
                    let modpacks: Vec<_> = self.packs.read(cx).listed().cloned().collect();
                    let picked = InstallChoices {
                        version: self.version.read(cx).selected_value().cloned(),
                        ..InstallChoices::default()
                    };
                    known_versions(&modpacks, &picked)
                }
            };
            self.offer_versions(&versions, &modpack.version, window, cx);
        }
        if modpack.mod_loader != ModLoader::Unknown {
            self.offer_loaders(modpack.mod_loader, window, cx);
        }
        remember(cx, LastUsed::Pack(&modpack));
        self.goes_elsewhere(cx);
    }

    fn goes_elsewhere(&mut self, cx: &mut Context<Self>) {
        self.target_changed(cx);
        self.progress = self.download(cx).unwrap_or_default();
        cx.notify();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use quadrant_core::{install::FileChoice, models::ModSource, modpacks::FREE_MODPACK};

    use super::*;
    use crate::{
        installs::{ModOp, Progress},
        local_packs::LocalPacks,
        minecraft_versions::MinecraftVersions,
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
        view.choices = Some(Choices::read(&host, view.item.mod_type));
        view.pickers = Loadable::Loading;
        view.versions.update(cx, |versions, cx| versions.fail(cx));
        view.offer(window, cx);
    }

    pub fn pick(
        view: &mut ModInstallView,
        place: Place,
        window: &mut Window,
        cx: &mut Context<ModInstallView>,
    ) {
        let picker = view.install_to.clone();
        picker.update(cx, |picker, cx| {
            picker.set_selected_value(&place, window, cx)
        });
        view.place_picked(&picker, &SelectEvent::Confirm(Some(place)), window, cx);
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
        let picked_last = InstallChoices {
            version: Some("-".into()),
            ..InstallChoices::default()
        };
        assert_eq!(known_versions(&packs, &picked_last), ["1.21.1"]);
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
                    for (name, version) in packs {
                        pick(view, Place::Modpack(name.into()), window, cx);
                        let request = view.request(cx).expect("it goes into the modpack");
                        assert_eq!(request.modpack.as_deref(), Some(name));
                        assert_eq!(request.content_location, None);
                        let FileChoice::Newest { minecraft, .. } = request.file else {
                            panic!("no link names a file");
                        };
                        assert_eq!(minecraft, version);
                    }
                    pick(view, Place::Location("minecraft".into()), window, cx);
                    let location = view.request(cx).unwrap().content_location;
                    assert_eq!(location.as_deref(), Some("minecraft"));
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
    fn a_picked_modpack_is_installed_for_what_it_is(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // CurseForge doesn't have most loaders.
        let item = result("JEI", ModSource::CurseForge, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(item), window, cx)
        });
        let alpha = modpack("Alpha", "1.12.2", ModLoader::Fabric);
        let made_later = [
            modpack("Snapshot", "25w14a", ModLoader::LegacyFabric),
            modpack("Bare", "-", ModLoader::Unknown),
        ];
        view.update_in(&mut cx, |view, window, cx| {
            let found = |packs, view: &mut ModInstallView, cx: &mut Context<_>| {
                view.packs.update(cx, |all, cx| all.found(Ok(packs), cx));
            };
            found(vec![alpha.clone()], view, cx);
            offer_offline(view, window, cx);
            found([vec![alpha], made_later.to_vec()].concat(), view, cx);
        });
        cx.run_until_parked();
        for (name, version, loader) in [
            ("Snapshot", "25w14a", ModLoader::LegacyFabric),
            ("Alpha", "1.12.2", ModLoader::Fabric),
            // It says neither, so what was picked stays.
            ("Bare", "1.12.2", ModLoader::Fabric),
        ] {
            view.update_in(&mut cx, |view, window, cx| {
                let (picker, name) = (view.modpack.clone(), name.to_string());
                picker.update(cx, |picker, cx| {
                    picker.set_selected_value(&name, window, cx);
                });
                view.modpack_picked(&picker, &SelectEvent::Confirm(Some(name)), window, cx);
                let request = view.request(cx).expect("the install can be pressed");
                let expected = FileChoice::Newest {
                    minecraft: version.into(),
                    loader,
                    record: None,
                };
                assert_eq!(request.file, expected);
            });
        }
    }

    #[gpui::test]
    fn an_open_page_offers_the_versions_once_there_is_a_connection(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let sodium = result("Sodium", ModSource::Online, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(sodium), window, cx)
        });
        let picked = |view: &ModInstallView, cx: &App| {
            let picker = view.version.read(cx);
            picker.selected_value().cloned()
        };
        view.update_in(&mut cx, |view, window, cx| {
            let beta = modpack("Beta", "1.19.4", ModLoader::Fabric);
            view.packs
                .update(cx, |packs, cx| packs.found(Ok(vec![beta]), cx));
            offer_offline(view, window, cx);
            assert_eq!(picked(view, cx).as_deref(), Some("1.19.4"));
            MinecraftVersions::refresh(cx);
        });
        test_app::wait_for(&mut cx, "the full list", |cx| {
            view.update_in(cx, |view, window, cx| {
                assert_eq!(picked(view, cx).as_deref(), Some("1.19.4"), "still picked");
                view.version.update(cx, |select, cx| {
                    select.set_selected_value(&"1.20.1".to_string(), window, cx);
                    let offered = select.selected_value().is_some();
                    select.set_selected_value(&"1.19.4".to_string(), window, cx);
                    offered
                })
            })
        });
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

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_instances_to_install_to_come_and_go_with_the_launcher(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut item = result("Faithful", ModSource::Online, 0, "");
        item.mod_type = ModType::ResourcePack;
        let from_search = OpenInstall {
            location: Some("instance:Survival".into()),
            ..opened(item)
        };
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            test_app::make_survival(&Backend::global(cx).host());
            ModInstallView::new(from_search, window, cx)
        });
        test_app::wait_for(&mut cx, "the install page's pickers", |cx| {
            view.read_with(cx, |view, _| view.offers())
        });
        let goes_to = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, cx| view.request(cx)?.content_location)
        };
        let token = "install-locations";
        let mut account = test_app::sign_in(token, &["launcher"], &mut cx);
        test_app::wait_for(&mut cx, "the instance", |cx| {
            goes_to(cx).as_deref() == Some("instance:Survival")
        });

        account.delete();
        account = test_app::sign_in(token, &[], &mut cx);
        test_app::wait_for(&mut cx, "the instance to go", |cx| {
            goes_to(cx).as_deref() == Some("minecraft")
        });
        account.delete();
        account = test_app::sign_in(token, &["launcher"], &mut cx);
        test_app::wait_for(&mut cx, "the instance", |cx| {
            goes_to(cx).as_deref() == Some("instance:Survival")
        });

        // What was picked stays while it is there.
        view.update_in(&mut cx, |view, window, cx| {
            pick(view, Place::Location("minecraft".into()), window, cx);
            view.load_choices(window, cx);
        });
        test_app::wait_for(&mut cx, "the locations", |cx| {
            view.read_with(cx, |view, _| view.reading.is_ready())
        });
        assert_eq!(goes_to(&mut cx).as_deref(), Some("minecraft"));
        account.delete();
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
