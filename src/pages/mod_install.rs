//! The install page for one mod: its details and dependencies, and where to
//! install it.

mod choices;
mod details;
pub mod files;
mod form;
mod last_used;
pub mod missing;
mod needed;
mod pack;
mod pack_op;
mod source;
mod transition;

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    select::{SearchableVec, SelectEvent, SelectState},
    v_flex,
};
use quadrant_core::{
    content::ContentLocation,
    install::FileChoice,
    models::{LocalModpack, ModLoader, ModType},
    providers::{FileQuery, Project},
};

use self::{
    choices::Choices, details::Details, files::Files, needed::Needed, transition::Transition,
};
pub use self::{
    last_used::{LastUsed, remember},
    pack::PackInstallView,
};
use crate::{
    favorites::FavoriteStore,
    i18n::t,
    installs::{InstallRequest, Installs, ModOp, Progress},
    loadable::Loadable,
    local_packs::LocalPacks,
    minecraft_versions::MinecraftVersions,
    motion::{CardId, Entrance},
    ops::{Ended, InFlight},
    pages::{
        install_location::{Place, is_pack},
        mod_grid,
    },
    widgets::{self, Choice},
};

/// What an install page is opened for, and from where.
#[derive(Clone)]
pub struct OpenInstall {
    pub item: Arc<Project>,
    /// The same mod on the other provider, where the opener knows it. The page
    /// looks for it otherwise.
    pub twin: Option<Arc<Project>>,
    /// Whether the mod is wanted from `item`'s provider, whichever the settings
    /// prefer.
    pub keeps_source: bool,
    /// The modpack to install into, unless another one is picked there.
    pub target: Option<String>,
    /// The content location the opener picked for a pack, instead of the
    /// target.
    pub location: Option<String>,
    /// The Minecraft version and loader the opener looked for. A modpack's page
    /// picks a version that is made for them.
    pub wanted: FileQuery,
    pub from: OpenedFrom,
}

#[derive(Clone)]
pub enum OpenedFrom {
    /// The mod's card.
    Card(CardId),
    /// A link, which may name the file to install. The page then doesn't ask
    /// for a version or loader.
    Link { file_id: Option<String> },
}

/// What the install page asks of the page that shows it.
pub enum InstallViewEvent {
    Close,
    /// Open the install page of a dependency.
    Open(OpenInstall),
}

type PickVersion = SelectState<SearchableVec<Choice<String>>>;
type PickLoader = SelectState<SearchableVec<Choice<ModLoader>>>;
type PickPlace = SelectState<SearchableVec<Choice<Place>>>;

pub struct ModInstallView {
    /// The mod at the provider it is installed from.
    item: Arc<Project>,
    /// The mod at the other provider, once it is known to be there.
    twin: Option<Arc<Project>>,
    /// Whether it may only come from `item`'s provider, which the user or the
    /// opener picked.
    keeps_source: bool,
    files: Files,
    needed: Needed,
    explicit_target: Option<String>,
    /// The file a link named, which the page then installs.
    file_id: Option<String>,
    packs: Entity<LocalPacks>,
    versions: Entity<MinecraftVersions>,
    /// What the pickers offer, once read, while the modpacks or the versions
    /// aren't yet.
    choices: Option<Choices>,
    reading: Task<()>,
    /// Whether the pickers are filled, or why they can't be.
    pickers: Loadable<()>,
    details: Loadable<Details>,
    version: Entity<PickVersion>,
    loader: Entity<PickLoader>,
    modpack: Entity<PickVersion>,
    /// The location the opener picked, while it is still listed.
    opener_location: Option<String>,
    /// Where a resource pack or shader can go besides the modpacks.
    locations: Vec<ContentLocation>,
    /// Where a resource pack or shader goes.
    install_to: Entity<PickPlace>,
    /// What the user chose there, which stays while it is offered.
    picked_place: Option<Place>,
    installs: Entity<Installs>,
    /// How far the last install into the picked modpack came, which stays up
    /// after it.
    progress: Progress,
    /// Its own, so each install page starts at the top.
    scroll: ScrollHandle,
    transition: Transition,
    /// The dependency cards coming in.
    entrance: Entrance,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<InstallViewEvent> for ModInstallView {}

impl ModInstallView {
    pub fn new(what: OpenInstall, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let transition = Transition::new(&what.from);
        let empty = || SearchableVec::new(Vec::new());
        let version: Entity<PickVersion> =
            cx.new(|cx| SelectState::new(empty(), None, window, cx).searchable(true));
        let loader: Entity<PickLoader> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let modpack: Entity<PickVersion> = cx.new(|cx| SelectState::new(empty(), None, window, cx));
        let install_to: Entity<PickPlace> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let packs = LocalPacks::global(cx);
        let versions = MinecraftVersions::refresh(cx);
        FavoriteStore::follow(cx);
        let installs = Installs::global(cx);
        let ops = InFlight::<ModOp>::global(cx);
        let subscriptions = vec![
            cx.observe(&installs, |this, _, cx| {
                this.follow_install(cx);
                cx.notify();
            }),
            cx.subscribe(&ops, |this, _, ended: &Ended<ModOp>, cx| {
                let picked = this.picked(cx);
                let is_this = this.records().any(|it| ended.op.downloads(&it.id, picked));
                if is_this && ended.result.is_ok() {
                    this.progress = Progress::FULL;
                }
            }),
            cx.subscribe(&version, |this, _, event: &SelectEvent<_>, cx| {
                let SelectEvent::Confirm(Some(version)) = event else {
                    return;
                };
                let version: &String = version;
                remember(cx, LastUsed::Version(Some(version)));
                this.target_changed(cx);
                cx.notify();
            }),
            cx.subscribe(&loader, |this, _, event: &SelectEvent<_>, cx| {
                let SelectEvent::Confirm(Some(loader)) = event else {
                    return;
                };
                remember(cx, LastUsed::Loader(Some(*loader)));
                this.target_changed(cx);
                cx.notify();
            }),
            cx.subscribe_in(&modpack, window, Self::modpack_picked),
            cx.subscribe_in(&install_to, window, Self::place_picked),
            cx.observe_in(&packs, window, |this, _, window, cx| {
                this.offer(window, cx);
                this.drop_installed_extras(cx);
                this.keep_plan(cx);
                cx.notify();
            }),
            cx.observe_in(&versions, window, |this, _, window, cx| {
                this.versions_read(window, cx);
                cx.notify();
            }),
        ];
        // Its instances are among the locations.
        #[cfg(feature = "launcher")]
        crate::launcher::observe_in(window, cx, Self::load_choices);
        let mut view = Self {
            item: what.item,
            twin: what.twin,
            keeps_source: what.keeps_source,
            files: Files::new(),
            needed: Needed::new(),
            explicit_target: what.target,
            file_id: match what.from {
                OpenedFrom::Link { file_id } => file_id,
                OpenedFrom::Card(_) => None,
            },
            packs,
            versions,
            choices: None,
            reading: Task::ready(()),
            pickers: Loadable::Loading,
            details: Loadable::Loading,
            version,
            loader,
            modpack,
            opener_location: what.location,
            locations: Vec::new(),
            install_to,
            picked_place: None,
            installs,
            progress: Progress::default(),
            scroll: ScrollHandle::new(),
            transition,
            entrance: Entrance::default(),
            _subscriptions: subscriptions,
        };
        view.follow_install(cx);
        view.load_choices(window, cx);
        view.load_details(cx);
        view.load_twin(window, cx);
        view
    }

    pub fn item(&self) -> &Project {
        &self.item
    }

    /// Whether the page is shrinking back into the card it grew out of,
    /// over what it returns to.
    pub fn closing(&self) -> bool {
        self.transition.closing()
    }

    /// Whether the page is still on its way out of its card.
    pub fn growing(&self) -> bool {
        self.transition.growing()
    }

    /// See [`Transition::beneath`].
    pub fn beneath(&mut self, cx: &App) -> f32 {
        self.transition.beneath(cx)
    }

    /// Leaves the page: one that grew out of a card first shrinks back into it,
    /// any other leaves at once.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.transition.closing() {
            return;
        }
        if !self.transition.close(cx) {
            cx.emit(InstallViewEvent::Close);
        }
        cx.notify();
    }

    /// Turns the page around if it closes and is what `what` asks for, and
    /// answers whether it did.
    pub fn reopen(&mut self, what: &OpenInstall, cx: &mut Context<Self>) -> bool {
        let same = self.item.id == what.item.id
            && self.explicit_target == what.target
            && self.opener_location == what.location;
        let turns = same && self.transition.reopen(&what.from);
        if turns {
            cx.notify();
        }
        turns
    }

    fn follow_install(&mut self, cx: &App) {
        if let Some(progress) = self.download(cx) {
            self.progress = progress;
        }
    }

    /// How far the mod is installed or updated in the picked modpack, while it
    /// is, from here or elsewhere.
    fn download(&self, cx: &App) -> Option<Progress> {
        let installs = self.installs.read(cx);
        // It may have been started where the mod was from the other provider.
        self.records()
            .find_map(|it| installs.download(&it.id, self.picked(cx), cx))
    }

    pub fn installing(&self, cx: &App) -> bool {
        self.download(cx).is_some()
    }

    /// The name of the modpack it goes into.
    fn picked<'a>(&self, cx: &'a App) -> Option<&'a str> {
        if is_pack(self.item.mod_type) {
            return match self.install_to.read(cx).selected_value()? {
                Place::Modpack(name) => Some(name),
                Place::Location(_) => None,
            };
        }
        self.modpack.read(cx).selected_value().map(String::as_str)
    }

    fn selected_modpack(&self, cx: &App) -> Option<Arc<LocalModpack>> {
        self.packs.read(cx).named(self.picked(cx)?).cloned()
    }

    /// The install the form describes, or `None` while it can't be made: its
    /// author bars other apps from it, the form is still loading, no version
    /// where one is picked, or a mod without a modpack.
    fn request(&self, cx: &App) -> Option<InstallRequest> {
        if !self.item.distributable || !matches!(self.pickers, Loadable::Ready(())) {
            return None;
        }
        let picked = self.files.picked().map(|file| &file.id);
        let file = match picked.or(self.file_id.as_ref()) {
            Some(file_id) => FileChoice::Exact(file_id.clone()),
            None => FileChoice::Newest {
                minecraft: self
                    .version
                    .read(cx)
                    .selected_value()
                    .filter(|version| !version.is_empty())?
                    .clone(),
                loader: self
                    .loader
                    .read(cx)
                    .selected_value()
                    .copied()
                    .unwrap_or(ModLoader::Unknown),
                record: (!self.keeps_source).then(|| Box::new((*self.item).clone())),
            },
        };
        let modpack = self.picked(cx).map(str::to_string);
        if self.item.mod_type == ModType::Mod && modpack.is_none() {
            return None;
        }
        Some(InstallRequest {
            id: self.item.id.clone(),
            source: self.item.source.clone(),
            mod_type: self.item.mod_type,
            file,
            modpack,
            content_location: match self.install_to.read(cx).selected_value() {
                Some(Place::Location(id)) => Some(id.clone()),
                Some(Place::Modpack(_)) | None => None,
            },
            extras: self.extra_wishes(cx),
            one_of_many: false,
            is_quick: false,
        })
    }

    /// Asks again for what depends on the picked version, loader, modpack and
    /// provider.
    fn target_changed(&mut self, cx: &mut Context<Self>) {
        self.list_files(cx);
        self.plan_again(cx);
    }

    /// Whether the pickers are filled.
    #[cfg(test)]
    pub fn offers(&self) -> bool {
        matches!(self.pickers, Loadable::Ready(()))
    }

    /// Whether the install can be pressed.
    #[cfg(test)]
    pub fn ready(&self, cx: &App) -> bool {
        self.request(cx).is_some()
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.request(cx) {
            InFlight::start(ModOp::Install(request), cx);
        }
    }
}

impl Render for ModInstallView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_width = window.viewport_size().width;
        self.entrance.frame(window, cx);
        let place = self.transition.frame(window, cx);
        if self.transition.over() {
            cx.emit(InstallViewEvent::Close);
        }
        let details = self.render_details(window_width, cx);
        let wide = mod_grid::at_least(window_width, 64.);
        let cancel = h_flex().child(
            widgets::cancel_button("cancel", t("cancel"), cx)
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        );
        let page = v_flex()
            .id("mod-install")
            .debug_selector(|| "mod-install".into())
            .size_full()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap_3()
            .px_4()
            .pt_2()
            .pb_5()
            .child(cancel)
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
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(details)
                            .children(self.render_files(cx))
                            .children(self.render_needed(cx))
                            .children(self.render_deps(window_width, cx)),
                    )
                    .child(
                        div()
                            .when(wide, |this| this.w(rems(22.)).flex_none())
                            .child(self.render_form(cx)),
                    ),
            );
        self.transition.draw(place.apply(page))
    }
}

#[cfg(test)]
pub mod tests {
    use quadrant_core::models::ModSource;

    use super::*;
    use crate::pages::search::logic::tests::{modpack, result};

    /// What `ask` gets from the host.
    pub fn from_host<T: Send + 'static, F>(
        cx: &mut gpui::VisualTestContext,
        ask: impl FnOnce(quadrant_host::QuadrantHost) -> F,
    ) -> T
    where
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let task = cx.update(|_, cx| crate::backend::Backend::global(cx).run(cx, ask));
        let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
        cx.update(|_, cx| {
            let answer = answer.clone();
            cx.spawn(async move |_| *answer.borrow_mut() = Some(task.await))
                .detach();
        });
        crate::test_app::wait_for(cx, "the host", |_| answer.borrow().is_some());
        answer.take().unwrap().unwrap()
    }

    /// `item`'s page opened by a link that names nothing else.
    pub fn opened(item: Project) -> OpenInstall {
        OpenInstall {
            item: item.into(),
            twin: None,
            keeps_source: true,
            target: None,
            location: None,
            wanted: FileQuery::default(),
            from: OpenedFrom::Link { file_id: None },
        }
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
