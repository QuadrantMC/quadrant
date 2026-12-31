//! The install page for one modpack: which of its versions, what it is called
//! here and how much memory the game gets.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{
    events::{HostEvent, ModStage},
    install::ProjectRef,
    models::ModSource,
    pack_dir::clean_name,
    providers::{FileQuery, Project, ProjectFile, ReleaseType, newest_release},
};

use super::{
    InstallViewEvent, OpenInstall, OpenedFrom,
    pack_op::{Got, PackOp},
    transition::Transition,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{compact_count, t, t_with},
    installs::Progress,
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::{Ended, InFlight, opener},
    pages::mod_ui::{self, source_label, type_key},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Choice, Picker},
};

/// The most versions that are listed.
const MOST_VERSIONS: usize = 200;

pub struct PackInstallView {
    item: Arc<Project>,
    packs: Entity<LocalPacks>,
    ops: Entity<InFlight<PackOp>>,
    /// The version a link named.
    linked: Option<String>,
    /// What the search was for.
    wanted: FileQuery,
    versions: Loadable<Versions>,
    name: Entity<InputState>,
    /// In MB. Only an instance has it.
    memory: Option<Picker<Option<u64>>>,
    progress: Progress,
    scroll: ScrollHandle,
    transition: Transition,
}

struct Versions {
    files: Vec<ProjectFile>,
    picker: Picker<String>,
}

impl EventEmitter<InstallViewEvent> for PackInstallView {}

impl PackInstallView {
    pub fn new(what: OpenInstall, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let transition = Transition::new(&what.from);
        let name = what.item.name.clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |_, _, cx| cx.notify()).detach();
        let ops = InFlight::<PackOp>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<PackOp>, cx| {
            if ended.op.project.id != this.item.id {
                return;
            }
            this.progress = Progress::default();
            if matches!(ended.result, Ok(Got::Made(_))) {
                this.close(cx);
            }
        })
        .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            this.heard(event, cx)
        })
        .detach();
        let this = Self {
            item: what.item,
            packs,
            ops,
            linked: match what.from {
                OpenedFrom::Link { file_id } => file_id,
                OpenedFrom::Card(_) => None,
            },
            wanted: what.wanted,
            versions: Loadable::Loading,
            name,
            memory: memory_picker(window, cx),
            progress: Progress::default(),
            scroll: ScrollHandle::new(),
            transition,
        };
        this.load_versions(window, cx);
        this.find_name(window, cx);
        this
    }

    pub fn item(&self) -> &Project {
        &self.item
    }

    pub fn closing(&self) -> bool {
        self.transition.closing()
    }

    pub fn growing(&self) -> bool {
        self.transition.growing()
    }

    /// See [`ModInstallView::close`](super::ModInstallView::close).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.transition.closing() {
            return;
        }
        if !self.transition.close(cx) {
            cx.emit(InstallViewEvent::Close);
        }
        cx.notify();
    }

    /// See [`ModInstallView::reopen`](super::ModInstallView::reopen).
    pub fn reopen(&mut self, what: &OpenInstall, cx: &mut Context<Self>) -> bool {
        let turns = self.item.id == what.item.id && self.transition.reopen(&what.from);
        if turns {
            cx.notify();
        }
        turns
    }

    fn heard(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        let Some(op) = self.running(cx) else { return };
        let (half, percent) = match event {
            HostEvent::ModProgress(progress)
                if progress.mod_id == op.project.id && progress.modpack.is_none() =>
            {
                match progress.stage {
                    ModStage::Download => (&mut self.progress.download, progress.progress),
                    ModStage::Install => return,
                }
            }
            HostEvent::ModpackDownloadProgress { modpack, progress } if *modpack == op.name => {
                self.progress.download = 100;
                (&mut self.progress.install, *progress)
            }
            _ => return,
        };
        *half = percent.percent().into();
        cx.notify();
    }

    /// The install of this modpack, while it runs.
    fn running(&self, cx: &App) -> Option<PackOp> {
        let mut ops = self.ops.read(cx).iter();
        ops.find(|op| op.project.id == self.item.id).cloned()
    }

    fn load_versions(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (source, id) = (self.item.source.clone(), self.item.id.clone());
        let task = Backend::global(cx).run(cx, move |_| async move {
            let provider = source.provider()?;
            let mut files = Vec::new();
            let mut query = FileQuery::default();
            loop {
                let page = provider.files(&id, query.clone()).await?;
                files.extend(page.files);
                match page.next {
                    Some(next) if files.len() < MOST_VERSIONS => query.offset = next,
                    _ => return Ok(files),
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.versions = match Loadable::from_result(result) {
                    Loadable::Ready(files) => Loadable::Ready(this.offer(files, window, cx)),
                    Loadable::Failed(error) => Loadable::Failed(error),
                    Loadable::Idle | Loadable::Loading => Loadable::Loading,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn offer(
        &self,
        files: Vec<ProjectFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Versions {
        let newest = newest_release(files.iter()).map(|file| &file.id);
        let choices = files.iter().map(|file| {
            let choice = Choice::new(version_label(file), file.id.clone());
            match file.release_type {
                ReleaseType::Release if Some(&file.id) == newest => choice.noted("newestRelease"),
                ReleaseType::Release => choice,
                ReleaseType::Beta => choice.noted("releaseBeta"),
                ReleaseType::Alpha => choice.noted("releaseAlpha"),
            }
        });
        let linked = self.linked.as_ref().and_then(|linked| {
            let mut ids = files.iter().map(|file| &file.id);
            ids.find(|id| *id == linked)
        });
        let suiting = newest_release(files.iter().filter(|file| self.is_wanted(file)));
        let picked = linked.or(suiting.map(|file| &file.id)).or(newest);
        let picked = picked.cloned().unwrap_or_default();
        let view = cx.entity().downgrade();
        let on_pick = move |_, cx: &mut App| {
            let _ = view.update(cx, |_, cx| cx.notify());
        };
        let picker = Picker::new(choices.collect(), &picked, on_pick, window, cx);
        Versions { files, picker }
    }

    /// Whether `file` is for the Minecraft version and loader the search was for.
    fn is_wanted(&self, file: &ProjectFile) -> bool {
        let FileQuery {
            minecraft, loader, ..
        } = &self.wanted;
        minecraft
            .as_ref()
            .is_none_or(|version| file.minecraft_versions.contains(version))
            && loader.is_none_or(|loader| file.loaders.contains(&loader))
    }

    /// Changes the name to one that no modpack has, unless the user already
    /// changed it.
    fn find_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.item.name.clone();
        let task = Backend::global(cx).run(cx, {
            let wanted = wanted.clone();
            move |host| async move { host.free_pack_name(&wanted) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(free) = task.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.name.update(cx, |name, cx| {
                    if name.value() == wanted.as_str() {
                        name.set_value(free, window, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn picked(&self, cx: &App) -> Option<&ProjectFile> {
        let Loadable::Ready(Versions { files, picker }) = &self.versions else {
            return None;
        };
        let picked = picker.selected(cx)?;
        files.iter().find(|file| file.id == *picked)
    }

    /// The name as typed, or why it can't be one.
    fn typed_name(&self, cx: &App) -> Result<String, SharedString> {
        let name =
            clean_name(&self.name.read(cx).value()).ok_or_else(|| t("modpackNameRequired"))?;
        let folder = name.to_lowercase();
        let mut packs = self.packs.read(cx).listed();
        if packs.any(|pack| pack.name.to_lowercase() == folder) {
            return Err(t("errorModpackExists"));
        }
        Ok(name)
    }

    fn op(&self, window: &Window, cx: &App) -> Option<PackOp> {
        let file = self.picked(cx)?;
        if !self.item.distributable || !file.distributable {
            return None;
        }
        let project = ProjectRef {
            provider: self.item.source.site()?,
            id: self.item.id.clone(),
        };
        let memory = self.memory.as_ref();
        let memory = memory.and_then(|memory| memory.selected(cx).copied().flatten());
        let name = self.typed_name(cx).ok()?;
        Some(PackOp::new(project, file.id.clone(), name, memory, window))
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(op) = self.op(window, cx) {
            self.progress = Progress::default();
            InFlight::start(op, cx);
        }
    }

    fn render_about(&self, clips: bool) -> Div {
        let item = &self.item;
        let source = source_label(&item.source);
        widgets::panel().p_5().min_w_0().child(
            h_flex()
                .items_start()
                .gap_4()
                .child(mod_ui::mod_icon(
                    &item.mod_icon_url,
                    &item.name,
                    rems(4.),
                    clips,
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
                                    t_with(type_key(&item.mod_type), &[("source", &source)]),
                                    &item.source,
                                ))
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(Icon::new(MdIcon::Download).size_3p5())
                                        .child(compact_count(item.download_count)),
                                ),
                        )
                        .when(!item.description.trim().is_empty(), |this| {
                            this.child(
                                div()
                                    .text_sm()
                                    .text_color(theme::palette().text_soft)
                                    .child(item.description.clone()),
                            )
                        }),
                ),
        )
    }

    fn render_form(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let running = self.running(cx);
        let can_install = running.is_none() && self.op(window, cx).is_some();
        let version = match &self.versions {
            Loadable::Idle | Loadable::Loading => h_flex()
                .h_10()
                .child(widgets::circular_progress("pack-versions")),
            Loadable::Failed(error) => div().child(error.clone()),
            Loadable::Ready(Versions { files, .. }) if files.is_empty() => {
                div().child(t("packNoVersions"))
            }
            Loadable::Ready(versions) => versions.picker.field().max_w_full(),
        };
        let label = t("name");
        let name = theme::field(
            Input::new(&self.name)
                .aria_label(label.clone())
                .appearance(false)
                .h_10()
                .rounded(theme::radius_pill()),
        );
        let wrong_name = self.typed_name(cx).err().filter(|_| running.is_none());
        let barred = !self.item.distributable
            || self
                .picked(cx)
                .is_some_and(|version| !version.distributable);
        let hint = |text: SharedString| {
            div()
                .mt_1p5()
                .text_xs()
                .text_color(theme::palette().text_muted)
                .child(text)
        };
        let id = self.item.id.clone();
        let install = opener(
            widgets::wide_button(
                "install-pack",
                if can_install {
                    Tone::Positive
                } else {
                    Tone::Control
                },
                t("packInstall"),
                MdIcon::Download,
                cx,
            ),
            move |op: &PackOp| op.project.id == id,
            |this: &mut Self, window, cx| this.install(window, cx),
            cx,
        )
        .debug_selector(|| "install-pack".into())
        .flex_1()
        .map(widgets::disabled_when(!can_install));
        let beside = match running.clone() {
            Some(op) => {
                widgets::wide_button("stop-pack", Tone::Control, t("packStop"), MdIcon::Close, cx)
                    .on_click(move |_, _, _| op.stop())
            }
            None => {
                let url = self.item.url.clone();
                widgets::wide_button(
                    "open-web",
                    Tone::Control,
                    t("openInTheWeb"),
                    MdIcon::OpenInNew,
                    cx,
                )
                .on_click(move |_, _, cx| crate::web::open_external(&url, cx))
            }
        };
        // Another one gets no instance, and its settings go nowhere.
        let makes_game = crate::launcher::can_play(cx);
        widgets::panel()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(field(t("packVersion"), version))
            .child(field(label, name).children(wrong_name.map(widgets::warning_note)))
            .children(self.memory.as_ref().filter(|_| makes_game).map(|memory| {
                let hint = hint(t("packMemoryHint"));
                field(t("packMemory"), memory.field().max_w_full()).child(hint)
            }))
            .when(
                self.item.source == ModSource::CurseForge && !barred,
                |this| this.child(hint(t("packWebsiteHint"))),
            )
            .when(barred, |this| {
                this.child(widgets::warning_note(t("thirdPartyDownloadDisabled")))
            })
            .when(running.is_some(), |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(widgets::progress_bar("downloaded", self.progress.download))
                        .child(widgets::progress_bar("installed", self.progress.install)),
                )
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(install)
                    .child(beside.flex_1()),
            )
    }
}

/// `control` under its label.
fn field(label: SharedString, control: impl IntoElement) -> Div {
    v_flex()
        .min_w_0()
        .child(
            div()
                .pb_1p5()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(label),
        )
        .child(control)
}

/// "1.3 · Forge · 1.16.5"
fn version_label(file: &ProjectFile) -> String {
    let loaders = file.loaders.iter().map(ToString::to_string);
    std::iter::once(file.name.clone())
        .chain(loaders)
        .chain(file.minecraft_versions.first().cloned())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// How much memory the instance gets, while the launcher makes one.
fn memory_picker(window: &mut Window, cx: &mut App) -> Option<Picker<Option<u64>>> {
    const GIGABYTES: [u64; 9] = [2, 3, 4, 5, 6, 8, 10, 12, 16];
    crate::launcher::is_shown(cx).then(|| {
        let amounts = GIGABYTES
            .into_iter()
            .map(|amount| Choice::new(format!("{amount} GB"), Some(amount * 1024)));
        let asked = Choice::translated("packMemoryAsked", None);
        let choices = std::iter::once(asked).chain(amounts).collect();
        Picker::new(choices, &None, |_, _| {}, window, cx)
    })
}

impl Render for PackInstallView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.transition.frame(window, cx);
        if self.transition.over() {
            cx.emit(InstallViewEvent::Close);
        }
        let cancel = h_flex().child(
            widgets::cancel_button("cancel", t("cancel"), cx)
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        );
        let page = v_flex()
            .id("pack-install")
            .debug_selector(|| "pack-install".into())
            .size_full()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap_3()
            .px_4()
            .pt_2()
            .pb_5()
            .child(cancel)
            .child(self.render_about(Prefs::global(cx).clip_icons))
            .child(self.render_form(window, cx));
        self.transition.draw(place.apply(page))
    }
}

#[cfg(test)]
mod tests;
