//! The install page for one mod, after `ModInstallPage` in the desktop app:
//! its details and dependencies, and where to install it.

use std::{rc::Rc, sync::Arc, time::Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, Window,
    div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Disableable as _, Icon, h_flex,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    v_flex,
};
use quadrant_core::{
    content::ContentLocation,
    mc_mod::{MinecraftVersion, Mod, ModType},
    models::{LocalModpack, ModLoader, ModSource},
};
use quadrant_host::{QuadrantHost, get_user_url};

use crate::{
    assets::MdIcon,
    backend::Backend,
    events::{ModProgress, ModStage, watch_mod_progress},
    i18n::{compact_count, describe, t, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    motion::{self, CardEntrance, HeroFrame},
    pages::{
        install_location::{self, LocationPicker, initial_location, is_pack},
        mod_grid,
        mod_ui::{
            self, CardPress, CardStatus, OnCardPress, mod_card, pack_label, source_label, type_key,
        },
        search::logic::{Provider, installed_in, loader_options},
    },
    prefs::Prefs,
    remote_images,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Choice},
};

/// One install of one mod, the only change the install and search pages
/// make.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallRequest {
    pub id: String,
    pub source: ModSource,
    pub mod_type: ModType,
    pub version: String,
    pub loader: ModLoader,
    /// The modpack a mod goes into. A pack follows it to wherever it is
    /// applied, or without one goes to the Minecraft folder.
    pub modpack: Option<String>,
    /// A content location a pack goes to instead, from the "Install to"
    /// picker. Never set for a mod.
    pub content_location: Option<String>,
    /// A specific file, from a link, instead of the newest for the version
    /// and loader.
    pub file_id: Option<String>,
}

impl InstallRequest {
    /// A one-click install from a search result into `target`, as the
    /// desktop app's card does when the result is auto-installable. A pack
    /// goes to `location` when the user picked one.
    pub fn into_target(item: &Mod, target: &LocalModpack, location: Option<String>) -> Self {
        Self {
            id: item.id.clone(),
            source: item.source.clone(),
            mod_type: item.mod_type,
            version: target.version.clone(),
            loader: target.mod_loader,
            modpack: Some(target.name.clone()),
            content_location: location.filter(|_| is_pack(item.mod_type)),
            file_id: None,
        }
    }

    pub async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        host.install_mod(
            self.id,
            self.version,
            self.loader,
            self.source,
            self.modpack,
            self.mod_type,
            self.file_id,
            self.content_location,
        )
        .await
    }
}

const LAST_VERSION: &str = "lastUsedVersion";
const LAST_LOADER: &str = "lastUsedAPI";
const LAST_MODPACK: &str = "lastUsedModpack";

/// The install choices saved by the last install or search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub version: Option<String>,
    pub loader: Option<ModLoader>,
    pub modpack: Option<String>,
}

impl Saved {
    fn load(host: &QuadrantHost) -> Self {
        let read = |key: &str| {
            host.get_config_value(key)
                .ok()
                .flatten()
                .and_then(|value| value.as_str().map(str::to_string))
                .filter(|value| !value.is_empty())
        };
        Self {
            version: read(LAST_VERSION),
            loader: read(LAST_LOADER)
                .map(ModLoader::from)
                .filter(|loader| *loader != ModLoader::Unknown),
            modpack: read(LAST_MODPACK),
        }
    }
}

/// Where the page proposes to install, before the user changes anything.
#[derive(Clone, Debug, PartialEq)]
pub struct Targets {
    pub version: String,
    pub loader: ModLoader,
    pub modpack: Option<String>,
}

/// Reconciles the opener's target and the saved choices with what exists,
/// so a deleted pack or an unlisted version never reaches the install. A
/// mod falls back to the saved, then the applied, then the first modpack;
/// packs follow only the opener's target.
pub fn initial_targets(
    mod_type: ModType,
    modpacks: &[Arc<LocalModpack>],
    versions: &[String],
    explicit: Option<&str>,
    saved: &Saved,
) -> Targets {
    let find = |name: Option<&str>| {
        name.and_then(|name| modpacks.iter().find(|modpack| modpack.name == name))
    };
    let explicit = find(explicit);
    let target = if mod_type == ModType::Mod {
        explicit
            .or_else(|| find(saved.modpack.as_deref()))
            .or_else(|| modpacks.iter().find(|modpack| modpack.is_applied))
            .or_else(|| modpacks.first())
    } else {
        explicit
    };
    let wanted = explicit
        .map(|modpack| modpack.version.clone())
        .or_else(|| saved.version.clone());
    let version = wanted
        .filter(|wanted| versions.contains(wanted))
        .or_else(|| target.map(|modpack| modpack.version.clone()))
        .or_else(|| versions.first().cloned())
        .unwrap_or_default();
    let loader = explicit
        .map(|modpack| modpack.mod_loader)
        .or(saved.loader)
        .or_else(|| target.map(|modpack| modpack.mod_loader))
        .unwrap_or(ModLoader::Unknown);
    Targets {
        version,
        loader,
        modpack: target.map(|modpack| modpack.name.clone()),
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
    fn entries(self) -> Vec<(&'static str, String)> {
        match self {
            Self::Pack(modpack) => vec![
                (LAST_MODPACK, modpack.name.clone()),
                (LAST_VERSION, modpack.version.clone()),
                (LAST_LOADER, modpack.mod_loader.to_string()),
            ],
            Self::Version(version) => {
                vec![(LAST_VERSION, version.unwrap_or_default().to_string())]
            }
            Self::Loader(loader) => {
                let loader = loader.map(|loader| loader.to_string());
                vec![(LAST_LOADER, loader.unwrap_or_default())]
            }
        }
    }
}

pub fn remember(cx: &App, used: LastUsed) {
    let entries = used.entries();
    Backend::global(cx).run_logged(
        cx,
        "save the last install choices",
        move |host| async move {
            for (key, value) in entries {
                host.set_config_value(key, value.into())?;
            }
            Ok(())
        },
    );
}

/// What the install page asks of the page that shows it.
pub enum InstallViewEvent {
    Close,
    /// Open the install page of a dependency, from its card's bounds.
    Open(Box<Mod>, Bounds<Pixels>),
    /// The install ended, with or without an error. An opener that kept the
    /// page alive for it lets go.
    Finished,
}

/// What the pickers offer beside the modpacks.
struct Choices {
    /// `None` when the list couldn't be read.
    versions: Option<Vec<String>>,
    saved: Saved,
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
            saved: Saved::load(host),
            locations,
        }
    }
}

/// The versions the user already works with, to offer while the full list
/// can't be read: the last one picked, the applied modpack's, the others'.
fn known_versions(modpacks: &[Arc<LocalModpack>], saved: &Saved) -> Vec<String> {
    let applied = modpacks.iter().filter(|modpack| modpack.is_applied);
    let packs = applied.chain(modpacks).map(|modpack| &modpack.version);
    let mut versions = Vec::new();
    for version in saved.version.iter().chain(packs) {
        if !versions.contains(version) {
            versions.push(version.clone());
        }
    }
    versions
}

/// What the providers say about a mod beside its own record.
struct Details {
    owners: Vec<String>,
    deps: Vec<Rc<Mod>>,
}

/// `list`'s answer, or nothing when it fails, so one failed request doesn't
/// take the other's answer with it.
async fn or_none<T>(what: &str, list: impl Future<Output = anyhow::Result<Vec<T>>>) -> Vec<T> {
    list.await.unwrap_or_else(|error| {
        log::warn!("Couldn't list the mod's {what}: {error:#}");
        Vec::new()
    })
}

type PickVersion = SelectState<SearchableVec<Choice<String>>>;
type PickLoader = SelectState<SearchableVec<Choice<ModLoader>>>;

pub struct ModInstallView {
    item: Mod,
    explicit_target: Option<String>,
    /// The file a link named. The page then installs it and doesn't ask for
    /// a version or loader, as `ModInstallPage`'s `fileId` does.
    file_id: Option<String>,
    packs: Entity<LocalPacks>,
    /// What the pickers offer, once read, while the modpacks aren't yet.
    choices: Option<Choices>,
    /// Whether the pickers are filled, or why they can't be.
    pickers: Loadable<()>,
    details: Loadable<Details>,
    version: Entity<PickVersion>,
    loader: Entity<PickLoader>,
    modpack: Entity<PickVersion>,
    /// The location the opener picked, while it is still listed.
    opener_location: Option<String>,
    install_to: Entity<LocationPicker>,
    running: Option<InstallRequest>,
    download_progress: i32,
    install_progress: i32,
    /// Its own, so each install page starts at the top.
    scroll: ScrollHandle,
    /// The page growing out of the card that opened it, or shrinking back.
    hero: Option<Hero>,
    /// The dependencies' `Mod.tsx` entrance, and where it puts them this
    /// frame.
    entrance: CardEntrance,
    card_frame: Option<(Pixels, f32)>,
    _progress: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<InstallViewEvent> for ModInstallView {}

/// `ModInstallPage`'s `expanded` page: its details grow out of the card it
/// was opened from and shrink back into it as it closes.
struct Hero {
    origin: Bounds<Pixels>,
    phase: HeroPhase,
}

/// Each phase's clock starts at the first frame that draws it.
enum HeroPhase {
    Opening(Option<Instant>),
    Rest,
    Closing(Option<Instant>),
}

impl Hero {
    /// Where the transition is this frame, `None` at rest. Asks for the
    /// next frame while it moves.
    fn frame(&mut self, window: &mut Window) -> Option<HeroFrame> {
        let (start, opening) = match &mut self.phase {
            HeroPhase::Rest => return None,
            HeroPhase::Opening(start) => (start, true),
            HeroPhase::Closing(start) => (start, false),
        };
        let elapsed = start.get_or_insert_with(Instant::now).elapsed();
        if opening {
            let Some(frame) = motion::hero_open(elapsed) else {
                self.phase = HeroPhase::Rest;
                return None;
            };
            window.request_animation_frame();
            return Some(frame);
        }
        // Held at the card until the opener takes the page away.
        if elapsed < motion::HERO_COLLAPSE {
            window.request_animation_frame();
        }
        Some(motion::hero_close(elapsed))
    }
}

impl ModInstallView {
    pub fn new(
        item: Mod,
        explicit_target: Option<String>,
        opener_location: Option<String>,
        origin: Option<Bounds<Pixels>>,
        file_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let empty = || SearchableVec::new(Vec::new());
        let version: Entity<PickVersion> =
            cx.new(|cx| SelectState::new(empty(), None, window, cx).searchable(true));
        let loader: Entity<PickLoader> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let modpack: Entity<PickVersion> = cx.new(|cx| SelectState::new(empty(), None, window, cx));
        let install_to = cx.new(|cx| LocationPicker::new(window, cx));
        let packs = LocalPacks::global(cx);
        let subscriptions = vec![
            cx.subscribe(&version, |_, _, event: &SelectEvent<_>, cx| {
                let SelectEvent::Confirm(Some(version)) = event else {
                    return;
                };
                let version: &String = version;
                remember(cx, LastUsed::Version(Some(version)));
                cx.notify();
            }),
            cx.subscribe(&loader, |_, _, event: &SelectEvent<_>, cx| {
                let SelectEvent::Confirm(Some(loader)) = event else {
                    return;
                };
                remember(cx, LastUsed::Loader(Some(*loader)));
                cx.notify();
            }),
            cx.subscribe_in(&modpack, window, Self::modpack_picked),
            cx.observe_in(&packs, window, |this, _, window, cx| {
                this.offer(window, cx);
                cx.notify();
            }),
        ];
        let id = item.id.clone();
        let progress = watch_mod_progress(cx, move |this: &mut Self, progress, cx| {
            if progress.mod_id == id {
                this.record(progress);
                cx.notify();
            }
        });
        let mut view = Self {
            item,
            explicit_target,
            file_id,
            packs,
            choices: None,
            pickers: Loadable::Loading,
            details: Loadable::Loading,
            version,
            loader,
            modpack,
            opener_location,
            install_to,
            running: None,
            download_progress: 0,
            install_progress: 0,
            scroll: ScrollHandle::new(),
            hero: origin.map(|origin| Hero {
                origin,
                phase: HeroPhase::Opening(None),
            }),
            entrance: CardEntrance::Rest,
            card_frame: None,
            _progress: progress,
            _subscriptions: subscriptions,
        };
        view.load_choices(window, cx);
        view.load_details(cx);
        view
    }

    pub fn item(&self) -> &Mod {
        &self.item
    }

    /// Whether the page is shrinking back into the card it grew out of,
    /// over what it returns to.
    pub fn closing(&self) -> bool {
        matches!(
            self.hero,
            Some(Hero {
                phase: HeroPhase::Closing(_),
                ..
            })
        )
    }

    /// Leaves the page: a page at rest that grew out of a card first
    /// shrinks back into it, as `ModInstallPage`'s `close` does; one still
    /// growing, or opened otherwise, leaves at once.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        match &mut self.hero {
            Some(Hero {
                phase: HeroPhase::Closing(_),
                ..
            }) => {}
            Some(
                hero @ Hero {
                    phase: HeroPhase::Rest,
                    ..
                },
            ) => {
                hero.phase = HeroPhase::Closing(None);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(motion::HERO_COLLAPSE).await;
                    let _ = this.update(cx, |_, cx| cx.emit(InstallViewEvent::Close));
                })
                .detach();
                cx.notify();
            }
            _ => cx.emit(InstallViewEvent::Close),
        }
    }

    fn record(&mut self, progress: ModProgress) {
        match progress.stage {
            ModStage::Download => self.download_progress = progress.percent,
            ModStage::Install => self.install_progress = progress.percent,
        }
    }

    fn load_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mod_type = self.item.mod_type;
        let task = Backend::global(cx).run(cx, move |host| async move {
            Ok(Choices::read(&host, mod_type, host.get_versions()).await)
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
    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let modpacks = match self.packs.read(cx).packs() {
            Loadable::Ready(modpacks) => modpacks.clone(),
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
        } else if matches!(self.pickers, Loadable::Ready(())) {
            let picked = self.modpack.read(cx).selected_value().cloned();
            self.offer_modpacks(&modpacks, picked.as_ref(), window, cx);
        }
    }

    fn offer_modpacks(
        &self,
        modpacks: &[Arc<LocalModpack>],
        picked: Option<&String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modpack.update(cx, |select, cx| {
            let choices: Vec<_> = modpacks
                .iter()
                .map(|modpack| Choice::new(pack_label(modpack), modpack.name.clone()))
                .collect();
            select.set_items(SearchableVec::new(choices), window, cx);
            if let Some(name) = picked {
                select.set_selected_value(name, window, cx);
            }
        });
    }

    fn fill_pickers(
        &self,
        versions: &[String],
        modpacks: &[Arc<LocalModpack>],
        saved: &Saved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = initial_targets(
            self.item.mod_type,
            modpacks,
            versions,
            self.explicit_target.as_deref(),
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
        let providers = match self.item.source {
            ModSource::CurseForge => vec![Provider::CurseForge],
            ModSource::Modrinth => vec![Provider::Modrinth],
            ModSource::Online | ModSource::Quadrant => Vec::new(),
        };
        let mut loaders = loader_options(&providers);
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
        self.offer_modpacks(modpacks, targets.modpack.as_ref(), window, cx);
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
    fn modpack_picked(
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
        cx.notify();
    }

    fn load_details(&mut self, cx: &mut Context<Self>) {
        let source = self.item.source.clone();
        let id = self.item.id.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            match source {
                ModSource::Modrinth => Ok(futures::join!(
                    or_none("owners", host.get_mod_owners_modrinth(id.clone())),
                    or_none("dependencies", host.get_mod_deps_modrinth(id)),
                )),
                #[cfg(feature = "curseforge")]
                ModSource::CurseForge => Ok(futures::join!(
                    or_none("owners", host.get_mod_owners_curseforge(id.clone())),
                    or_none("dependencies", host.get_mod_deps_curseforge(id)),
                )),
                _ => Err(anyhow::anyhow!("No details for mods from this source.")),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.details = Loadable::from_result(result.map(|(owners, deps)| Details {
                    owners,
                    deps: deps.into_iter().map(Rc::new).collect(),
                }));
                this.entrance.restart();
                cx.notify();
            });
        })
        .detach();
    }

    fn selected_modpack<'a>(&self, cx: &'a App) -> Option<&'a LocalModpack> {
        let name = self.modpack.read(cx).selected_value()?;
        self.packs.read(cx).named(name).map(Arc::as_ref)
    }

    /// The install the form describes, or `None` while it can't be made:
    /// still loading, no version where one is picked, or a mod without a
    /// modpack.
    fn request(&self, cx: &App) -> Option<InstallRequest> {
        if !matches!(self.pickers, Loadable::Ready(())) {
            return None;
        }
        let version = self
            .version
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default();
        let modpack = self.modpack.read(cx).selected_value().cloned();
        if (self.file_id.is_none() && version.is_empty())
            || (self.item.mod_type == ModType::Mod && modpack.is_none())
        {
            return None;
        }
        Some(InstallRequest {
            id: self.item.id.clone(),
            source: self.item.source.clone(),
            mod_type: self.item.mod_type,
            version,
            loader: self
                .loader
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(ModLoader::Unknown),
            // A pack's is the opener's target, which it follows when no
            // location is picked.
            modpack,
            content_location: self
                .install_to
                .read(cx)
                .selected(cx)
                .filter(|_| is_pack(self.item.mod_type)),
            file_id: self.file_id.clone(),
        })
    }

    /// Whether the install can be pressed.
    #[cfg(test)]
    pub fn ready(&self, cx: &App) -> bool {
        self.request(cx).is_some()
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let Some(request) = self.request(cx) else {
            return;
        };
        self.running = Some(request.clone());
        self.download_progress = 0;
        self.install_progress = 0;
        let task = Backend::global(cx).run(cx, move |host| request.perform(host));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                match result {
                    Ok(()) => {
                        snackbar::show(cx, SnackbarKind::Success, t("downloadSuccess"));
                        LocalPacks::changed(cx);
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.emit(InstallViewEvent::Finished);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether an install is running. The opener keeps a closed page alive
    /// until it ends, so its result is still reported.
    pub fn installing(&self) -> bool {
        self.running.is_some()
    }

    /// The details panel; without its background while `revealed`, when
    /// the reveal paints it.
    fn render_details(
        &self,
        window_width: Pixels,
        revealed: bool,
        round_icon: bool,
        cx: &App,
    ) -> impl IntoElement {
        let item = &self.item;
        let source = source_label(&item.source);
        let type_key = type_key(&item.mod_type);
        let owners = match &self.details {
            Loadable::Ready(details) => details.owners.clone(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => Vec::new(),
        };
        widgets::panel()
            .p_5()
            .min_w_0()
            .when(revealed, |this| this.bg(gpui::transparent_black()))
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(mod_ui::mod_icon(
                        &item.mod_icon_url,
                        &item.name,
                        rems(4.),
                        round_icon,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BLACK)
                                    .child(item.name.clone()),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::palette().text_muted)
                                    .child(mod_ui::source_pill(
                                        t_with(type_key, &[("source", &source)]),
                                        &item.source,
                                    ))
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .items_center()
                                            .child(Icon::new(MdIcon::Download).size_3p5())
                                            .child(compact_count(item.download_count)),
                                    )
                                    .when(
                                        item.source == ModSource::Modrinth
                                            && !item.license.is_empty(),
                                        |this| {
                                            this.child(t_with(
                                                "licensedUnder",
                                                &[("license", &item.license)],
                                            ))
                                        },
                                    ),
                            )
                            .when(!item.description.trim().is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_sm()
                                        .text_color(theme::palette().text_soft)
                                        .child(item.description.clone()),
                                )
                            })
                            .when(!owners.is_empty(), |this| {
                                this.child(h_flex().mt_1().flex_wrap().gap_1p5().children(
                                    owners.into_iter().enumerate().map(|(index, owner)| {
                                        let url = get_user_url(owner.clone(), item.source.clone());
                                        h_flex()
                                            .id(("owner", index))
                                            .h_7()
                                            .px_2p5()
                                            .gap_1()
                                            .items_center()
                                            .rounded_full()
                                            .bg(theme::palette().control)
                                            .hover(|this| this.bg(theme::palette().control_hover))
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::palette().text_badge)
                                            .child(Icon::new(MdIcon::Person).size_3p5())
                                            .child(owner)
                                            .on_click(move |_, _, cx| {
                                                crate::web::open_external(&url, cx)
                                            })
                                    }),
                                ))
                            }),
                    ),
            )
            .when(!item.thumbnail_urls.is_empty(), |this| {
                this.child(
                    div()
                        .mt_4()
                        .grid()
                        .grid_cols(mod_grid::screenshot_columns(window_width) as u16)
                        .gap_2()
                        .children(item.thumbnail_urls.iter().enumerate().map(|(index, url)| {
                            let open = url.clone();
                            div()
                                .id(("thumbnail", index))
                                .w_full()
                                .aspect_ratio(16. / 9.)
                                .overflow_hidden()
                                .rounded_2xl()
                                .bg(theme::palette().page)
                                .cursor_pointer()
                                .on_click(move |_, _, cx| crate::web::open_external(&open, cx))
                                .children(remote_images::img(url, cx).map(|shot| {
                                    shot.size_full()
                                        .rounded_2xl()
                                        .object_fit(gpui::ObjectFit::Cover)
                                }))
                        })),
                )
            })
    }

    fn render_deps(
        &self,
        window_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let Loadable::Ready(Details { deps, .. }) = &self.details else {
            return None;
        };
        if deps.is_empty() {
            return None;
        }
        let selected = self.selected_modpack(cx).cloned();
        let on_press: OnCardPress<Self> = Rc::new(|_, press, item, origin, _, cx| match press {
            CardPress::Primary(_) | CardPress::Open => {
                cx.emit(InstallViewEvent::Open(Box::new(item.clone()), origin))
            }
            CardPress::Delete | CardPress::Select => {}
        });
        let cards: Vec<_> = deps
            .iter()
            .enumerate()
            .map(|(index, dep)| {
                let status = CardStatus {
                    installed: installed_in(dep, selected.as_ref()).is_some(),
                    ..CardStatus::default()
                };
                motion::card_at(
                    mod_card(index, dep, status, None, on_press.clone(), cx),
                    self.card_frame,
                )
                .into_any_element()
            })
            .collect();
        Some(
            widgets::panel()
                .p_5()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(theme::palette().text_muted)
                        .child(Icon::new(MdIcon::Extension).size_4())
                        .child(
                            t("dependencies")
                                .trim_end()
                                .trim_end_matches(':')
                                .to_string(),
                        )
                        .child(count_badge(deps.len())),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(mod_grid::dependency_columns(window_width) as u16)
                        .gap_2()
                        .children(cards),
                ),
        )
    }

    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = &self.item;
        let is_mod = item.mod_type == ModType::Mod;
        let picks_targets = self.file_id.is_none();
        let selected = self.selected_modpack(cx);
        let installed = installed_in(item, selected);
        let reinstall = installed.is_some();
        let modpack_name = selected.map(|modpack| modpack.name.clone());
        let can_install = self.running.is_none() && self.request(cx).is_some();
        let showing_progress = self.running.is_some() || self.download_progress > 0;
        let note = installed.map(|installed_from| {
            let modpack = modpack_name.clone().unwrap_or_default();
            if installed_from == item.source {
                t_with("alreadyInstalledIn", &[("modpack", &modpack)])
            } else {
                t_with(
                    "alreadyInstalledOtherProvider",
                    &[
                        ("modpack", &modpack),
                        ("source", &source_label(&installed_from)),
                    ],
                )
            }
        });
        let field = |label: &str, control: gpui::AnyElement| {
            v_flex()
                .child(
                    div()
                        .mb_1p5()
                        .text_size(px(13.))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(theme::palette().text_muted)
                        .child(t(label)),
                )
                .child(control)
        };
        let body = match &self.pickers {
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_4()
                .justify_center()
                .child(widgets::circular_progress("progress"))
                .into_any_element(),
            Loadable::Failed(error) => div().child(error.clone()).into_any_element(),
            Loadable::Ready(_) => v_flex()
                .gap_3()
                .when(picks_targets, |this| {
                    this.child(field("chooseVersion", picker(Select::new(&self.version))))
                })
                .when(is_mod && picks_targets, |this| {
                    this.child(field(
                        "choosePreferredAPI",
                        picker(Select::new(&self.loader)),
                    ))
                })
                .when(is_mod, |this| {
                    this.child(field("chooseModpack", picker(Select::new(&self.modpack))))
                })
                .children(
                    self.install_to
                        .read(cx)
                        .select()
                        .map(|select| field("installedContentInstallTo", picker(select))),
                )
                .into_any_element(),
        };
        let install_tone = if can_install {
            Tone::Positive
        } else {
            Tone::Control
        };
        widgets::panel()
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .child(body)
            .when_some(note, |this, note| this.child(widgets::warning_note(note)))
            .when(showing_progress, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(widgets::progress_bar(self.download_progress))
                        .child(widgets::progress_bar(self.install_progress)),
                )
            })
            .child(
                h_flex()
                    .mt_1()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        widgets::wide_button(
                            "install",
                            install_tone,
                            t(if reinstall { "reinstall" } else { "download" }),
                            MdIcon::Download,
                            cx,
                        )
                        .flex_1()
                        .loading(self.running.is_some())
                        .disabled(!can_install)
                        .on_click(cx.listener(|this, _, _, cx| this.install(cx))),
                    )
                    .child({
                        let url = item.url.clone();
                        widgets::wide_button(
                            "open-web",
                            Tone::Control,
                            t("openInTheWeb"),
                            MdIcon::OpenInNew,
                            cx,
                        )
                        .flex_1()
                        .on_click(move |_, _, cx| crate::web::open_external(&url, cx))
                    }),
            )
    }
}

fn picker<E: gpui::Styled + IntoElement>(select: E) -> gpui::AnyElement {
    select
        .h_10()
        .rounded_full()
        .bg(theme::palette().control)
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .into_any_element()
}

fn count_badge(count: usize) -> impl IntoElement {
    div()
        .min_w_5()
        .h_5()
        .px_1p5()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme::palette().primary)
        .text_color(theme::palette().on_accent)
        .text_size(rems(11. / theme::FONT_SIZE))
        .child(count.to_string())
}

impl Render for ModInstallView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_width = window.viewport_size().width;
        self.card_frame = self.entrance.frame(window);
        let hero = self
            .hero
            .as_mut()
            .and_then(|hero| Some((hero.origin, hero.frame(window)?)));
        let details = self.render_details(
            window_width,
            hero.is_some(),
            Prefs::global(cx).clip_icons,
            cx,
        );
        let details = match hero {
            Some((origin, frame)) => motion::reveal(
                details,
                origin,
                frame.remaining,
                theme::palette().surface,
                theme::PANEL_RADIUS,
            )
            .into_any_element(),
            None => details.into_any_element(),
        };
        // `data-expand-rest`: the panels that rise and fade in after the
        // details start growing, and fade out as they shrink.
        let rest = move |panel: gpui::Div| match hero {
            Some((_, frame)) => panel
                .relative()
                .top(frame.rest_offset)
                .opacity(frame.rest_opacity),
            None => panel,
        };
        let wide = mod_grid::at_least(window_width, 64.);
        let cancel = h_flex().child(
            widgets::cancel_button("cancel", t("cancel"), cx)
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        );
        v_flex()
            .id("mod-install")
            .size_full()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap_3()
            .px_4()
            .pt_2()
            .pb_5()
            // The page it returns to shows beneath as it closes, so Cancel
            // fades out with the other panels rather than float over it.
            .child(if self.closing() { rest(cancel) } else { cancel })
            // `lg:grid-cols-[minmax(0,1fr)_22rem]`: the form beside the
            // details from Tailwind's `lg` up, below them before that.
            .child(
                div()
                    .flex()
                    .gap_3()
                    .map(|this| {
                        if wide {
                            this.flex_row().items_start()
                        } else {
                            this.flex_col()
                        }
                    })
                    .child(
                        v_flex().flex_1().min_w_0().gap_3().child(details).children(
                            self.render_deps(window_width, cx)
                                .map(|deps| rest(div().child(deps))),
                        ),
                    )
                    .child(rest(
                        div()
                            .when(wide, |this| this.w(rems(22.)).flex_none())
                            .child(self.render_form(cx)),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pages::search::logic::tests::{modpack, result},
        test_app,
    };
    use quadrant_core::models::InstalledMod;

    fn versions() -> Vec<String> {
        ["1.21.1", "1.20.1"].map(String::from).to_vec()
    }

    /// [`modpack`]s as the store hands them out.
    fn packs<const N: usize>(modpacks: [LocalModpack; N]) -> Vec<Arc<LocalModpack>> {
        modpacks.map(Arc::new).to_vec()
    }

    #[test]
    fn the_openers_target_wins() {
        let packs = packs([
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
        ]);
        let saved = Saved {
            version: Some("1.21.1".into()),
            loader: Some(ModLoader::Quilt),
            modpack: Some("Alpha".into()),
        };
        assert_eq!(
            initial_targets(ModType::Mod, &packs, &versions(), Some("Beta"), &saved),
            Targets {
                version: "1.20.1".into(),
                loader: ModLoader::Forge,
                modpack: Some("Beta".into()),
            }
        );
    }

    #[test]
    fn a_mod_falls_back_to_saved_then_applied_then_first() {
        let mut packs = packs([
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
        ]);
        let saved = Saved {
            modpack: Some("Gone".into()),
            ..Saved::default()
        };
        let first = initial_targets(ModType::Mod, &packs, &versions(), None, &saved);
        assert_eq!(first.modpack.as_deref(), Some("Alpha"));
        Arc::make_mut(&mut packs[1]).is_applied = true;
        let applied = initial_targets(ModType::Mod, &packs, &versions(), Some("Gone"), &saved);
        assert_eq!(
            applied,
            Targets {
                version: "1.20.1".into(),
                loader: ModLoader::Forge,
                modpack: Some("Beta".into()),
            }
        );
    }

    #[test]
    fn an_unlisted_saved_version_gives_way() {
        let packs = packs([modpack("Alpha", "1.21.1", ModLoader::Fabric)]);
        let saved = Saved {
            version: Some("0.0.1".into()),
            loader: Some(ModLoader::Quilt),
            modpack: None,
        };
        let targets = initial_targets(ModType::Mod, &packs, &versions(), None, &saved);
        assert_eq!(targets.version, "1.21.1");
        assert_eq!(targets.loader, ModLoader::Quilt);
    }

    #[test]
    fn packs_follow_only_the_openers_target() {
        let mut packs = packs([modpack("Alpha", "1.20.1", ModLoader::Fabric)]);
        Arc::make_mut(&mut packs[0]).is_applied = true;
        let targets = initial_targets(
            ModType::ShaderPack,
            &packs,
            &versions(),
            None,
            &Saved::default(),
        );
        assert_eq!(
            targets,
            Targets {
                version: "1.21.1".into(),
                loader: ModLoader::Unknown,
                modpack: None,
            }
        );
        assert_eq!(
            initial_targets(ModType::Mod, &[], &[], None, &Saved::default()).version,
            ""
        );
    }

    #[test]
    fn the_versions_in_use_stand_in_for_the_full_list() {
        let mut packs = packs([
            modpack("Alpha", "1.21.1", ModLoader::Fabric),
            modpack("Beta", "1.20.1", ModLoader::Forge),
            modpack("Gamma", "1.21.1", ModLoader::Fabric),
        ]);
        Arc::make_mut(&mut packs[1]).is_applied = true;
        let mut saved = Saved::default();
        assert_eq!(known_versions(&packs, &saved), ["1.20.1", "1.21.1"]);
        saved.version = Some("1.19.4".into());
        assert_eq!(
            known_versions(&packs, &saved),
            ["1.19.4", "1.20.1", "1.21.1"]
        );
    }

    #[test]
    fn the_next_install_starts_from_what_was_used_last() {
        let dir = tempfile::tempdir().unwrap();
        let (data, mc) = (dir.path().join("data"), dir.path().join("mc"));
        let host = crate::startup::build_host(Some(data), Some(mc), None, ["", "", ""]).unwrap();
        let after = |used: LastUsed| {
            for (key, value) in used.entries() {
                host.set_config_value(key, value.into()).unwrap();
            }
            Saved::load(&host)
        };
        let mut saved = Saved {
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
                ModInstallView::new(item, None, None, None, None, window, cx)
            });
            let offline = async { Err(anyhow::anyhow!("offline")) };
            let choices = runtime.block_on(Choices::read(&host, mod_type, offline));
            test_app::wait_for(&mut cx, "the modpacks", |cx| {
                view.read_with(cx, |view, cx| view.packs.read(cx).named("Beta").is_some())
            });
            view.update_in(&mut cx, |view, window, cx| {
                view.choices = Some(choices);
                view.offer(window, cx);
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
                    assert_eq!(request.version, version);
                }
            });
        }
    }

    #[gpui::test]
    fn a_dependency_installed_meanwhile_is_marked_installed(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let iris = result("Iris", ModSource::Online, 0, "");
        let sodium = result("Sodium", ModSource::Online, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(iris, None, None, None, None, window, cx)
        });
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Fabric))
            .unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));
        test_app::wait_for(&mut cx, "the pickers", |cx| {
            view.read_with(cx, |view, cx| view.ready(cx))
        });
        let installed = |view: &ModInstallView, cx: &App| {
            installed_in(&sodium, view.selected_modpack(cx)).is_some()
        };
        view.read_with(&cx, |view, cx| assert!(!installed(view, cx)));
        let jar = "https://example.com/sodium.jar".to_string();
        let entry = InstalledMod::minimal(sodium.id.clone(), ModSource::Online, jar);
        runtime
            .block_on(host.register_mod(entry, "Alpha".into()))
            .unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));
        test_app::wait_for(&mut cx, "the dependency's new state", |cx| {
            view.read_with(cx, |view, cx| installed(view, cx))
        });
    }

    #[test]
    fn only_a_pack_goes_to_a_picked_location() {
        let target = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let mut item = result("Bliss", ModSource::Modrinth, 0, "");
        let location = || Some("prism:survival".to_string());
        assert_eq!(
            InstallRequest::into_target(&item, &target, location()).content_location,
            None
        );
        item.mod_type = ModType::ShaderPack;
        let request = InstallRequest::into_target(&item, &target, location());
        assert_eq!(request.content_location, location());
        assert_eq!(request.modpack.as_deref(), Some("Alpha"));
    }
}
