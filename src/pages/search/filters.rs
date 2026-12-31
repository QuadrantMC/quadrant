//! The filters sidebar: what a search is narrowed to, and where its results
//! are installed. `sidebar.rs` draws it.

mod sidebar;

use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, ScrollHandle, Task, Window};
use gpui_component::select::{SearchableVec, SelectEvent, SelectState};
use quadrant_core::{
    models::{LocalModpack, ModLoader, stated_version},
    providers::{Provider, SearchCategory, SearchQuery},
    search::{MergedCategory, merge_categories},
    settings,
};

use super::logic::{Chip, ContentType, Filters, Section, sections};
use crate::{
    backend::Backend,
    loadable::Loadable,
    local_packs::LocalPacks,
    minecraft_versions::MinecraftVersions,
    motion::Ramp,
    pages::{
        install_location::LocationPicker,
        mod_install::{LastUsed, remember},
        mod_ui::pack_label,
    },
    widgets::Choice,
};

type Picker<V> = Entity<SelectState<SearchableVec<Choice<V>>>>;

/// The saved filters on their way into the panel. Until they are there,
/// changes neither search nor save.
enum Boot {
    Reading,
    /// They may name a modpack, and the modpacks aren't read yet.
    Read(Saved),
    Done,
}

struct Saved {
    filters: Filters,
    open: bool,
}

/// A search finds something else now.
pub struct FiltersChanged;

pub struct FiltersPanel {
    filters: Filters,
    open: bool,
    /// How far the panel is unfolded.
    unfolded: Ramp,
    /// Facet sections the user folded away, by header.
    folded: Vec<String>,
    categories: Loadable<Vec<MergedCategory>>,
    /// `categories` grouped for the sidebar, made as they load.
    facets: Vec<Section>,
    packs: Entity<LocalPacks>,
    versions: Entity<MinecraftVersions>,
    target_picker: Picker<Option<String>>,
    version_picker: Picker<Option<String>>,
    /// Where a quick-installed pack goes. Not saved: it follows the
    /// content type.
    install_to: Entity<LocationPicker>,
    scroll: ScrollHandle,
    loading_categories: Task<()>,
    boot: Boot,
    /// What was asked for before the saved filters were read.
    wanted: Option<Wanted>,
}

/// What a page asks Search for.
enum Wanted {
    Kind(ContentType),
    /// Content that goes into the modpack of this name.
    Into(String, ContentType),
    /// See [`FiltersPanel::aim_at`].
    #[cfg(feature = "launcher")]
    AnyModFor(String),
}

impl EventEmitter<FiltersChanged> for FiltersPanel {}

impl FiltersPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let target_picker =
            cx.new(|cx| SelectState::new(SearchableVec::new(vec![no_target()]), None, window, cx));
        let version_picker = cx.new(|cx| {
            SelectState::new(SearchableVec::new(vec![any_version()]), None, window, cx)
                .searchable(true)
        });
        let packs = LocalPacks::global(cx);
        cx.observe_in(&packs, window, |this, _, window, cx| {
            this.offer_targets(window, cx);
            this.finish_boot(window, cx);
            cx.notify();
        })
        .detach();
        let versions = MinecraftVersions::refresh(cx);
        cx.observe_in(&versions, window, |this, _, window, cx| {
            this.offer_versions(window, cx);
        })
        .detach();
        cx.subscribe_in(&target_picker, window, |this, _, event, window, cx| {
            let SelectEvent::Confirm(Some(name)) = event else {
                return;
            };
            this.pick_target(name.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(&version_picker, window, |this, _, event, window, cx| {
            let SelectEvent::Confirm(Some(version)) = event else {
                return;
            };
            let version = version.clone();
            remember(cx, LastUsed::Version(version.as_deref()));
            let target = this.target_modpack(cx);
            this.change(window, cx, |filters| {
                filters.set_version(version, target.as_deref())
            });
        })
        .detach();
        // Its instances are among the locations.
        #[cfg(feature = "launcher")]
        crate::launcher::observe_in(window, cx, Self::revalidate_locations);
        let mut panel = Self {
            filters: Filters::default(),
            open: true,
            unfolded: Ramp::resting(true),
            folded: Vec::new(),
            categories: Loadable::Idle,
            facets: Vec::new(),
            packs,
            versions,
            target_picker,
            version_picker,
            install_to: cx.new(|cx| LocationPicker::new(window, cx)),
            scroll: ScrollHandle::new(),
            loading_categories: Task::ready(()),
            boot: Boot::Reading,
            wanted: None,
        };
        panel.offer_targets(window, cx);
        panel.offer_versions(window, cx);
        panel.start_boot(window, cx);
        panel
    }

    fn start_boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            let config = host.config_values()?;
            let saved = settings::SEARCH_FILTERS.read(&config);
            Ok(Saved {
                open: !saved.filters_collapsed,
                filters: Filters::restore(
                    saved,
                    settings::CURSEFORGE.read(&config),
                    settings::MODRINTH.read(&config),
                ),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.boot = Boot::Read(result.unwrap_or_else(|error| {
                    log::warn!("Couldn't read the search filters: {error:#}");
                    Saved {
                        filters: Filters::default(),
                        open: true,
                    }
                }));
                this.finish_boot(window, cx);
            });
        })
        .detach();
    }

    /// Restores the saved filters once they and the modpacks are read, and
    /// searches with them.
    fn finish_boot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.packs.read(cx).packs(), Loadable::Loading)
            || !matches!(self.boot, Boot::Read(_))
        {
            return;
        }
        let Boot::Read(saved) = std::mem::replace(&mut self.boot, Boot::Done) else {
            return;
        };
        self.filters = saved.filters;
        let wanted = self.wanted.take();
        if let Some(Wanted::Kind(content)) = wanted {
            self.filters.select_content(content);
            self.save(cx);
        }
        self.open = saved.open;
        self.unfolded = Ramp::resting(saved.open);
        if self.target_modpack(cx).is_none() {
            self.filters.target = None;
        }
        self.load_locations(window, cx);
        self.sync_pickers(window, cx);
        self.load_categories(cx);
        cx.emit(FiltersChanged);
        match wanted {
            Some(Wanted::Into(modpack, content)) => self.search_into(modpack, content, window, cx),
            #[cfg(feature = "launcher")]
            Some(Wanted::AnyModFor(modpack)) => self.aim_at(modpack, window, cx),
            Some(Wanted::Kind(_)) | None => {}
        }
    }

    /// Has `content` searched for that goes into `modpack`.
    pub fn search_into(
        &mut self,
        modpack: String,
        content: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.booted() {
            self.wanted = Some(Wanted::Into(modpack, content));
            return;
        }
        if self.filters.content != content {
            self.select_content(content, window, cx);
        }
        self.pick_target(Some(modpack), window, cx);
    }

    /// [`Self::search_into`] for mods without the other filters, which could hide the
    /// one mod that is wanted.
    #[cfg(feature = "launcher")]
    pub fn aim_at(&mut self, modpack: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.booted() {
            self.wanted = Some(Wanted::AnyModFor(modpack));
            return;
        }
        self.change(window, cx, Filters::clear_all);
        self.search_into(modpack, ContentType::Mods, window, cx);
    }

    /// Fills the target picker with the modpacks as they are now.
    fn offer_targets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let choices: Vec<_> = std::iter::once(no_target())
            .chain(self.packs.read(cx).listed().map(|modpack| {
                let choice = Choice::new(pack_label(modpack), Some(modpack.name.clone()));
                if modpack.is_applied {
                    choice.noted("currentModpack")
                } else {
                    choice
                }
            }))
            .collect();
        let target = self.filters.target.clone();
        self.target_picker.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(choices), window, cx);
            picker.set_selected_value(&target, window, cx);
        });
    }

    /// Fills the version picker with "Any version", the list once there is
    /// one, and the version searched for, which may be a snapshot.
    fn offer_versions(&self, window: &mut Window, cx: &mut Context<Self>) {
        let versions = match self.versions.read(cx).list() {
            Loadable::Ready(versions) => &versions[..],
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        };
        let version = self.filters.version.clone();
        let missing = version
            .iter()
            .filter(|version| stated_version(version).is_some() && !versions.contains(version));
        let choices: Vec<_> = std::iter::once(any_version())
            .chain(
                missing
                    .chain(versions)
                    .map(|version| Choice::new(version.clone(), Some(version.clone()))),
            )
            .collect();
        self.version_picker.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(choices), window, cx);
            picker.set_selected_value(&version, window, cx);
        });
    }

    /// Re-reads the Minecraft versions and the "Install to" locations as the
    /// page is shown again.
    pub fn revalidate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        MinecraftVersions::refresh(cx);
        self.revalidate_locations(window, cx);
    }

    fn revalidate_locations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.filters.content.mod_type();
        self.install_to
            .update(cx, |picker, cx| picker.revalidate(mod_type, window, cx));
    }

    /// Whether the saved filters are restored, and searched with.
    pub fn booted(&self) -> bool {
        matches!(self.boot, Boot::Done)
    }

    pub fn filters(&self) -> &Filters {
        &self.filters
    }

    fn categories(&self) -> &[MergedCategory] {
        match &self.categories {
            Loadable::Ready(categories) => categories,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// The filters that can be taken back one by one.
    pub fn chips(&self) -> Vec<Chip> {
        self.filters.chips(self.categories())
    }

    /// The providers a search asks.
    pub fn active_providers(&self) -> Vec<Provider> {
        self.filters.active_providers(self.categories())
    }

    /// Whether the search asks one provider alone, so that is where what it
    /// finds is installed from.
    pub fn keeps_source(&self) -> bool {
        self.active_providers().len() == 1 && Provider::available().len() > 1
    }

    /// See [`Filters::requests`].
    pub fn requests(&self, query: &str, offsets: &[usize]) -> Vec<(Provider, SearchQuery)> {
        self.filters.requests(query, self.categories(), offsets)
    }

    /// The content location a pack goes to, when one is picked.
    pub fn install_location(&self, cx: &App) -> Option<String> {
        self.install_to.read(cx).selected(cx)
    }

    /// The modpack the results install into, while it exists.
    pub fn target_modpack(&self, cx: &App) -> Option<Arc<LocalModpack>> {
        self.pickable(self.filters.target.as_ref()?, cx)
    }

    /// The modpack called `name`, if the target picker offers it.
    fn pickable(&self, name: &str, cx: &App) -> Option<Arc<LocalModpack>> {
        let mut packs = self.packs.read(cx).listed();
        packs.find(|modpack| modpack.name == name).cloned()
    }

    /// Applies a filter change, saves the filters and has them searched with.
    pub fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Filters),
    ) {
        let before = self.filters.clone();
        edit(&mut self.filters);
        if self.filters == before {
            return;
        }
        if self.filters.content != before.content {
            self.load_locations(window, cx);
        }
        if self.filters.content != before.content
            || self.filters.curseforge != before.curseforge
            || self.filters.modrinth != before.modrinth
        {
            self.load_categories(cx);
        }
        self.sync_pickers(window, cx);
        self.save(cx);
        cx.emit(FiltersChanged);
    }

    pub fn select_content(
        &mut self,
        content: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.booted() {
            self.wanted = Some(Wanted::Kind(content));
            return;
        }
        self.change(window, cx, |filters| filters.select_content(content));
    }

    fn load_locations(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.filters.content.mod_type();
        self.install_to.update(cx, |picker, cx| {
            picker.load_for_search(mod_type, window, cx)
        });
    }

    pub fn pick_target(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modpack = name.and_then(|name| self.pickable(&name, cx));
        if let Some(modpack) = &modpack {
            remember(cx, LastUsed::Pack(modpack));
        }
        self.change(window, cx, |filters| {
            filters.select_target(modpack.as_deref())
        });
    }

    fn pick_loader(
        &mut self,
        loader: Option<ModLoader>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        remember(cx, LastUsed::Loader(loader));
        let target = self.target_modpack(cx);
        self.change(window, cx, |filters| {
            filters.set_loader(loader, target.as_deref())
        });
    }

    /// Points the pickers at the filters after a change made elsewhere,
    /// such as a removed chip.
    fn sync_pickers(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.filters.target.clone();
        self.target_picker.update(cx, |picker, cx| {
            picker.set_selected_value(&target, window, cx)
        });
        self.install_to.update(cx, |picker, cx| {
            picker.offer_modpack(target.is_some(), window, cx);
        });
        self.offer_versions(window, cx);
    }

    fn save(&self, cx: &mut Context<Self>) {
        if !self.booted() {
            return;
        }
        let saved = self.filters.to_saved(!self.open);
        Backend::global(cx).save(cx, "save the search filters", |values| {
            settings::SEARCH_FILTERS.write(values, saved)
        });
    }

    fn load_categories(&mut self, cx: &mut Context<Self>) {
        let curseforge = self.filters.curseforge && Provider::CurseForge.is_available();
        let modrinth = self.filters.modrinth;
        let mod_type = self.filters.content.mod_type();
        self.categories = Loadable::Loading;
        self.facets.clear();
        let task = Backend::global(cx).run(cx, move |_| async move {
            let fetch = |enabled: bool, provider: Provider| async move {
                if !enabled {
                    return Vec::new();
                }
                // A provider without facets leaves the sidebar without them.
                provider.categories(mod_type).await.unwrap_or_default()
            };
            let (curseforge, modrinth): (Vec<SearchCategory>, _) = futures::join!(
                fetch(curseforge, Provider::CurseForge),
                fetch(modrinth, Provider::Modrinth)
            );
            Ok(merge_categories(&curseforge, &modrinth))
        });
        self.loading_categories = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.categories = Loadable::from_result(result);
                this.facets = sections(this.categories());
                // Picked categories gain or lose provider ids with the
                // taxonomy, which changes the requests.
                if !this.filters.selected.is_empty() {
                    cx.emit(FiltersChanged);
                }
                cx.notify();
            });
        });
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        self.save(cx);
        cx.notify();
    }

    /// Whether the panel is on its way to being open or folded away.
    pub fn is_folding(&self) -> bool {
        self.unfolded.moving()
    }
}

fn no_target() -> Choice<Option<String>> {
    Choice::translated("noTargetModpack", None)
}

fn any_version() -> Choice<Option<String>> {
    Choice::translated("anyVersion", None)
}

#[cfg(test)]
pub mod tests {
    use quadrant_core::content::{ContentLocation, ContentLocationKind};

    use super::*;
    use crate::{pages::search::logic::tests::modpack, test_app};

    #[gpui::test]
    fn a_modpack_made_elsewhere_can_be_picked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        let _watch = cx.update(|_, cx| LocalPacks::watch(cx));
        wait_until_booted(&panel, &mut cx);
        let pick = |cx: &mut gpui::VisualTestContext| {
            panel.update_in(cx, |panel, window, cx| {
                panel.pick_target(Some("Beta".into()), window, cx);
                panel.filters.target.clone()
            })
        };
        assert_eq!(pick(&mut cx), None);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(host.create_modpack("Beta".into(), "1.20.1".into(), ModLoader::Forge))
            .unwrap();
        test_app::wait_for(&mut cx, "the new modpack", |cx| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(50));
            pick(cx).is_some()
        });
    }

    #[gpui::test]
    fn mods_for_a_modpack_are_searched_for_as_soon_as_that_is_possible(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Alpha", "Beta"] {
            let folder = dir.path().join("mc/modpacks").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let manifest = format!(
                r#"{{"modConfigVersion":"2","name":"{name}","version":"1.21.1","modLoader":"Fabric","mods":[]}}"#
            );
            std::fs::write(folder.join("modConfigV2.json"), manifest).unwrap();
        }
        let (panel, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            let mut panel = FiltersPanel::new(window, cx);
            // The saved filters aren't read yet.
            panel.search_into("Alpha".into(), ContentType::Mods, window, cx);
            panel
        });
        let target = |cx: &gpui::VisualTestContext| {
            panel.read_with(cx, |panel, _| panel.filters.target.clone())
        };
        wait_until_booted(&panel, &mut cx);
        assert_eq!(target(&cx).as_deref(), Some("Alpha"));

        panel.update_in(&mut cx, |panel, window, cx| {
            panel.select_content(ContentType::Shaders, window, cx);
            panel.search_into("Beta".into(), ContentType::Mods, window, cx);
        });
        assert_eq!(target(&cx).as_deref(), Some("Beta"));
        panel.read_with(&cx, |panel, _| {
            assert_eq!(panel.filters.content, ContentType::Mods)
        });
    }

    #[gpui::test]
    fn a_kind_asked_for_at_once_wins_over_the_saved_one(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            let mut panel = FiltersPanel::new(window, cx);
            panel.select_content(ContentType::Shaders, window, cx);
            assert!(!panel.booted());
            panel
        });
        wait_until_booted(&panel, &mut cx);
        let content = panel.read_with(&cx, |panel, _| panel.filters.content);
        assert_eq!(content, ContentType::Shaders);
    }

    /// Picks a Minecraft version as the picker does, if it is offered.
    fn offers(panel: &Entity<FiltersPanel>, cx: &mut gpui::VisualTestContext) -> bool {
        panel.update_in(cx, |panel, window, cx| {
            panel.version_picker.update(cx, |picker, cx| {
                picker.set_selected_value(&Some("1.20.1".into()), window, cx);
                picker.selected_value().is_some()
            })
        })
    }

    #[gpui::test]
    fn a_section_that_unfolds_comes_in(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        wait_until_booted(&panel, &mut cx);
        test_app::wait_for(&mut cx, "the answer about the categories", |cx| {
            panel.read_with(cx, |panel, _| {
                !matches!(panel.categories, Loadable::Loading | Loadable::Idle)
            })
        });
        let fold = |folded: &[&str], cx: &mut gpui::VisualTestContext| {
            panel.update(cx, |panel, cx| {
                panel.categories = Loadable::Ready(vec![MergedCategory {
                    key: "magic".into(),
                    name: "Magic".into(),
                    header: "categories".into(),
                    curseforge_id: None,
                    modrinth_id: Some("magic".into()),
                }]);
                panel.facets = sections(panel.categories());
                panel.folded = folded.iter().map(ToString::to_string).collect();
                cx.notify();
            });
            cx.run_until_parked();
        };
        fold(&["categories"], &mut cx);
        test_app::at_rest(&mut cx);
        assert!(cx.debug_bounds("category-magic").is_none());
        fold(&[], &mut cx);
        assert!(test_app::comes_in("category-magic", &mut cx) > 0.);
    }

    #[gpui::test]
    fn the_version_searched_for_shows_without_a_list(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        wait_until_booted(&panel, &mut cx);
        panel.update_in(&mut cx, |panel, window, cx| {
            panel.versions.update(cx, |versions, cx| versions.fail(cx));
            panel.change(window, cx, |filters| {
                filters.version = Some("1.19.4".into())
            });
            let picked = panel.version_picker.read(cx).selected_value();
            assert_eq!(picked, Some(&Some("1.19.4".into())));
        });
    }

    #[gpui::test]
    fn the_versions_are_offered_once_there_is_a_connection(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        wait_until_booted(&panel, &mut cx);
        let versions = panel.read_with(&cx, |panel, _| panel.versions.clone());
        versions.update(&mut cx, |versions, cx| versions.fail(cx));
        assert!(!offers(&panel, &mut cx));
        panel.update_in(&mut cx, |panel, window, cx| {
            edit(panel, |filters| filters.version = Some("1.21.1".into()));
            panel.revalidate(window, cx)
        });
        test_app::wait_for(&mut cx, "the version searched for", |cx| {
            panel.read_with(cx, |panel, cx| {
                let picked = panel.version_picker.read(cx).selected_value();
                picked == Some(&Some("1.21.1".into()))
            })
        });
        assert!(offers(&panel, &mut cx));
    }

    #[gpui::test]
    fn a_changed_modpack_leaves_what_is_typed_into_a_picker(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        wait_until_booted(&panel, &mut cx);
        test_app::wait_for(&mut cx, "the versions", |cx| offers(&panel, cx));
        panel.update_in(&mut cx, |panel, window, cx| {
            panel.version_picker.update(cx, |picker, cx| {
                picker.set_selected_value(&None, window, cx);
                picker.focus(window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.simulate_input("1.20");
        cx.update(|_, cx| {
            LocalPacks::global(cx).update(cx, |packs, cx| {
                let alpha = modpack("Alpha", "1.21.1", ModLoader::Quilt);
                packs.found(Ok(vec![alpha]), cx)
            });
        });
        cx.simulate_keystrokes("down enter");
        let picked = panel.read_with(&cx, |panel, _| panel.filters.version.clone());
        assert_eq!(picked.as_deref(), Some("1.20.1"));
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_instances_to_install_to_come_and_go_with_the_launcher(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            test_app::make_survival(&Backend::global(cx).host());
            FiltersPanel::new(window, cx)
        });
        wait_until_booted(&panel, &mut cx);
        panel.update_in(&mut cx, |panel, window, cx| {
            panel.select_content(ContentType::ResourcePacks, window, cx)
        });
        let offered = |cx: &mut gpui::VisualTestContext| {
            panel.read_with(cx, |panel, cx| panel.install_to.read(cx).select().is_some())
        };
        let mut account = test_app::sign_in("search-locations", &["launcher"], &mut cx);
        test_app::wait_for(&mut cx, "the instance", offered);

        account.delete();
        test_app::sign_in("search-locations", &[], &mut cx);
        test_app::wait_for(&mut cx, "the instance to go", |cx| !offered(cx));
    }

    #[gpui::test]
    fn a_picked_location_is_said_to_win_over_the_modpack(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = test_app::open(dir.path(), cx, FiltersPanel::new);
        wait_until_booted(&panel, &mut cx);
        panel.update_in(&mut cx, |panel, window, cx| {
            panel.filters.content = ContentType::ResourcePacks;
            panel.filters.target = Some("Alpha".into());
            for (location, says) in [
                (
                    None,
                    "What you install goes into this modpack, for its version.",
                ),
                (
                    Some("prism:survival"),
                    "What you install goes where “Install to” says.",
                ),
            ] {
                pick_location(panel, location, window, cx);
                assert_eq!(panel.target_hint(cx), says);
            }
        });
    }

    pub fn wait_until_booted(panel: &Entity<FiltersPanel>, cx: &mut gpui::VisualTestContext) {
        test_app::wait_for(cx, "the filters", |cx| {
            panel.read_with(cx, |panel, _| panel.booted())
        });
    }

    /// Changes the filters without having them searched with.
    pub fn edit(panel: &mut FiltersPanel, edit: impl FnOnce(&mut Filters)) {
        edit(&mut panel.filters);
    }

    /// Picks `location` of Minecraft's folder and the launcher instance
    /// `prism:survival`, or the automatic one.
    pub fn pick_location(
        panel: &FiltersPanel,
        location: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let locations = ["minecraft", "prism:survival"].map(|id| ContentLocation {
            id: id.into(),
            kind: ContentLocationKind::Minecraft,
            name: id.into(),
            path: String::new(),
            minecraft_version: None,
            mod_loader: None,
            sections: Vec::new(),
        });
        let location = location.map(str::to_string);
        panel.install_to.update(cx, |picker, cx| {
            picker.set_locations(locations.into(), location, window, cx)
        });
    }
}
