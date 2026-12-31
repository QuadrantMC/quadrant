//! The choice of a Minecraft version, a mod loader and the loader's version,
//! for a new instance and for one there is.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::{
    launcher::{
        instance::{Instance, InstanceLoader, LoaderVersion},
        loaders::{self, ListedLoader},
        manifest::{RECENT, RELAXED, VersionKind, VersionList},
    },
    models::ModLoader,
};

use super::ui;
use crate::{
    backend::Backend,
    i18n::{describe, t, t_with},
    loadable::{Loadable, Reload},
    theme::Tone,
    widgets::{self, Choice, Picker},
};

mod notes;

/// The versions that each loader has for one Minecraft version, or why they
/// can't be listed. A loader without any isn't here.
type Loaders = Vec<(ModLoader, Listed)>;
type Listed = Result<Vec<ListedLoader>, SharedString>;

/// What is chosen, whether it is there or not.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Game {
    pub minecraft_version: String,
    pub loader: Option<InstanceLoader>,
}

impl Game {
    /// What `instance` has.
    pub fn of(instance: &Instance) -> Self {
        Self {
            minecraft_version: instance.minecraft_version.clone(),
            loader: instance.loader.clone(),
        }
    }
}

pub struct GameForm {
    /// Without a Minecraft version until the list of them is read.
    game: Game,
    versions: Loadable<VersionList>,
    snapshots: bool,
    /// Those for the chosen Minecraft version.
    loaders: Loadable<Loaders>,
    reading_loaders: Reload,
    version: Picker<String>,
    loader: Picker<Option<ModLoader>>,
    loader_version: Picker<LoaderVersion>,
    /// On a page, where each choice has a line. In a dialog they are beside each
    /// other.
    in_rows: bool,
    /// Something the pickers offer or show changed since they were drawn.
    stale: bool,
}

impl GameForm {
    /// With `game` chosen, or else the newest release without a loader.
    pub fn new(game: Option<Game>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let version = Picker::searchable(
            Vec::new(),
            &String::new(),
            {
                let this = this.clone();
                move |version, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_version(version, cx));
                }
            },
            window,
            cx,
        );
        let loader = Picker::new(
            Vec::new(),
            &None,
            {
                let this = this.clone();
                move |kind, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_loader(kind, cx));
                }
            },
            window,
            cx,
        );
        let loader_version = Picker::searchable(
            Vec::new(),
            &LoaderVersion::Latest,
            move |version, cx| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(loader) = &mut this.game.loader {
                        loader.version = version;
                    }
                    this.changed(cx);
                });
            },
            window,
            cx,
        );
        let mut this = Self {
            game: game.unwrap_or_default(),
            versions: Loadable::Loading,
            snapshots: false,
            loaders: Loadable::Idle,
            reading_loaders: Reload::default(),
            version,
            loader,
            loader_version,
            in_rows: false,
            stale: true,
        };
        this.read_versions(cx);
        this.read_loaders(cx);
        this
    }

    pub fn in_rows(mut self) -> Self {
        self.in_rows = true;
        self
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Chooses `game`, as a modpack that needs it does.
    pub fn choose(&mut self, game: Game, cx: &mut Context<Self>) {
        if game == self.game {
            return;
        }
        self.game = game;
        self.read_loaders(cx);
        self.changed(cx);
    }

    fn choose_version(&mut self, version: String, cx: &mut Context<Self>) {
        if version == self.game.minecraft_version {
            return;
        }
        self.game.minecraft_version = version;
        // An exact version belongs to one Minecraft version.
        if let Some(loader) = &mut self.game.loader
            && matches!(loader.version, LoaderVersion::Exact { .. })
        {
            loader.version = LoaderVersion::Latest;
        }
        self.read_loaders(cx);
        self.changed(cx);
    }

    fn choose_loader(&mut self, kind: Option<ModLoader>, cx: &mut Context<Self>) {
        if kind != self.game.loader.as_ref().map(|loader| loader.kind) {
            self.game.loader = kind.map(|kind| InstanceLoader {
                kind,
                version: LoaderVersion::Latest,
            });
        }
        self.changed(cx);
    }

    fn read_versions(&mut self, cx: &mut Context<Self>) {
        self.versions = Loadable::Loading;
        let task = Backend::global(cx).run(cx, |host| async move {
            VersionList::load(host.launcher().shared(), RECENT).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.versions = Loadable::from_result(result);
                let mut first = false;
                if let Loadable::Ready(list) = &this.versions {
                    first = this.game.minecraft_version.is_empty();
                    if first {
                        this.game.minecraft_version = list.latest.release.clone();
                    }
                    // The one that is chosen has to be in the list.
                    let chosen = list.find(&this.game.minecraft_version);
                    this.snapshots |= chosen.is_ok_and(|v| v.kind != VersionKind::Release);
                }
                if first {
                    this.read_loaders(cx);
                }
                this.changed(cx);
            });
        })
        .detach();
        self.changed(cx);
    }

    /// Reads which loaders have the chosen Minecraft version. An answer for
    /// another one is dropped.
    fn read_loaders(&mut self, cx: &mut Context<Self>) {
        let minecraft = self.game.minecraft_version.clone();
        if minecraft.is_empty() {
            return;
        }
        self.loaders = Loadable::Loading;
        let task = Backend::global(cx).run(cx, move |host| async move {
            let shared = host.launcher().shared().clone();
            Ok(loaders::available(&shared, &minecraft, RELAXED).await)
        });
        self.reading_loaders.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loaders = Loadable::from_result(result.map(|loaders| {
                    let loaders = loaders.into_iter();
                    loaders
                        .map(|(kind, versions)| (kind, versions.map_err(describe)))
                        .filter(|(_, versions)| !matches!(versions, Ok(versions) if versions.is_empty()))
                        .collect()
                }));
                this.changed(cx);
            });
        }));
    }

    /// What is known of the chosen loader's versions.
    fn answer(&self) -> Option<&Listed> {
        let kind = self.game.loader.as_ref()?.kind;
        let Loadable::Ready(loaders) = &self.loaders else {
            return None;
        };
        let (_, listed) = loaders.iter().find(|(each, _)| *each == kind)?;
        Some(listed)
    }

    fn listed(&self) -> Option<&[ListedLoader]> {
        self.answer()?.as_deref().ok()
    }

    /// The loader's version that the choice means now.
    fn meant(&self) -> Option<&ListedLoader> {
        loaders::choose(self.listed()?, &self.game.loader.as_ref()?.version)
    }

    /// Whether the chosen loader is known not to have the chosen versions.
    fn is_missing(&self) -> bool {
        self.game.loader.is_some()
            && matches!(self.loaders, Loadable::Ready(_))
            && !matches!(self.answer(), Some(Err(_)))
            && self.meant().is_none()
    }

    /// What is chosen, unless it is known not to exist. Without a connection it
    /// isn't known, and the install will tell.
    pub fn chosen(&self) -> Option<Game> {
        let is_there = !self.game.minecraft_version.is_empty() && !self.is_missing();
        is_there.then(|| self.game.clone())
    }

    /// "Fabric 1.21.1", for an instance nobody gave a name.
    pub fn suggested_name(&self) -> String {
        let version = &self.game.minecraft_version;
        match &self.game.loader {
            Some(loader) => format!("{} {version}", loader.kind),
            None => format!("Minecraft {version}"),
        }
    }

    /// Whether the chosen Minecraft version came out before `other`, whose
    /// worlds it then can't open.
    pub fn is_before(&self, other: &str) -> bool {
        let Loadable::Ready(list) = &self.versions else {
            return false;
        };
        let released = |id: &str| list.find(id).ok().map(|version| version.release_time);
        released(&self.game.minecraft_version) < released(other)
    }

    /// Has the pickers offer and show what is known now.
    fn update_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let chosen = &self.game.minecraft_version;
        let mut versions: Vec<_> = match &self.versions {
            Loadable::Ready(list) => {
                let shown = list.versions.iter();
                let shown = shown.filter(|v| self.snapshots || v.kind == VersionKind::Release);
                shown
                    .map(|v| Choice::new(v.id.clone(), v.id.clone()))
                    .collect()
            }
            _ => Vec::new(),
        };
        if !chosen.is_empty() && !versions.iter().any(|choice| choice.value == *chosen) {
            versions.insert(0, Choice::new(chosen.clone(), chosen.clone()));
        }
        self.version.offer(versions, chosen, window, cx);

        let kind = self.game.loader.as_ref().map(|loader| loader.kind);
        let mut kinds: Vec<_> = match &self.loaders {
            Loadable::Ready(loaders) => loaders.iter().map(|(kind, _)| *kind).collect(),
            _ => Vec::new(),
        };
        kinds.extend(kind.filter(|kind| !kinds.contains(kind)));
        let choices = std::iter::once(Choice::translated("noLoader", None)).chain(
            kinds
                .into_iter()
                .map(|kind| Choice::new(kind.to_string(), Some(kind))),
        );
        self.loader.offer(choices.collect(), &kind, window, cx);

        let Some(loader) = &self.game.loader else {
            return;
        };
        let listed = self.listed().unwrap_or_default();
        let mut choices = vec![Choice::translated("latestVersion", LoaderVersion::Latest)];
        if listed.iter().any(|version| version.recommended) {
            let recommended = LoaderVersion::Recommended;
            choices.push(Choice::translated("recommendedVersion", recommended));
        }
        choices.extend(listed.iter().map(|listed| {
            let version = listed.version.clone();
            let choice = Choice::new(version.clone(), LoaderVersion::Exact { version });
            if listed.recommended {
                choice.noted("recommendedNote")
            } else if !listed.stable {
                choice.noted("betaNote")
            } else {
                choice
            }
        }));
        let chosen = &loader.version;
        if !choices.iter().any(|choice| choice.value == *chosen) {
            choices.push(match chosen {
                LoaderVersion::Exact { version } => Choice::new(version.clone(), chosen.clone()),
                _ => Choice::translated("recommendedVersion", chosen.clone()),
            });
        }
        self.loader_version.offer(choices, chosen, window, cx);
    }

    fn show_snapshots(&mut self, show: bool, cx: &mut Context<Self>) {
        self.snapshots = show;
        self.changed(cx);
    }

    fn render_snapshots(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let snapshots = self.snapshots;
        let switch = widgets::setting_switch("snapshots", snapshots)
            .debug_selector(|| "snapshots".into())
            .on_click(cx.listener(move |this, _, _, cx| this.show_snapshots(!snapshots, cx)));
        ui::switch_row(switch, t("showSnapshots"))
    }

    fn failed_versions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Loadable::Failed(error) = &self.versions else {
            return None;
        };
        let retry = widgets::small_pill_button("retry", Tone::Control, t("tryAgain"), None, cx)
            .on_click(cx.listener(|this, _, _, cx| {
                this.read_versions(cx);
                this.read_loaders(cx);
            }));
        let failed = v_flex()
            .gap_2()
            .items_start()
            .child(ui::problem(t_with(
                "versionsFailed",
                &[("error", error.as_ref())],
            )))
            .child(retry);
        Some(failed.into_any_element())
    }
}

impl Render for GameForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_pickers(window, cx);
        let version = self.version.field().debug_selector(|| "version".into());
        let loader = self.loader.field().debug_selector(|| "loader".into());
        let loader_version = self.game.loader.is_some().then(|| {
            let picker = self.loader_version.field();
            picker.debug_selector(|| "loader-version".into())
        });
        let form = v_flex().gap_4();
        let form = if self.in_rows {
            let label = t("showSnapshots");
            let snapshots = self.snapshots;
            let switch = ui::switch("snapshots", label.clone(), snapshots)
                .on_click(cx.listener(move |this, _, _, cx| this.show_snapshots(!snapshots, cx)));
            form.gap_3()
                .child(ui::row(t("minecraftVersion"), None, ui::wide(version)))
                .children(self.failed_versions(cx))
                .child(ui::row(label, None, switch))
                .child(ui::row(t("loader"), None, ui::wide(loader)))
                .children(
                    loader_version
                        .map(|picker| ui::row(t("loaderVersion"), None, ui::wide(picker))),
                )
        } else {
            form.child(
                ui::columns()
                    .child(ui::field(t("minecraftVersion"), version))
                    .child(ui::field(t("loader"), loader)),
            )
            .children(self.failed_versions(cx))
            .child(self.render_snapshots(cx))
            .children(
                loader_version
                    .map(|picker| ui::columns().child(ui::field(t("loaderVersion"), picker))),
            )
        };
        form.children(self.render_notes(cx))
    }
}
