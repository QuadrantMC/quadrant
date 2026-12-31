//! The form of the install page: where the mod goes, and the install itself.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement as _, Styled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, select::Select, v_flex};
use quadrant_core::models::ModType;

use super::ModInstallView;
use crate::{
    assets::MdIcon,
    i18n::{t, t_count, t_with},
    installs::ModOp,
    loadable::Loadable,
    motion,
    ops::opener,
    pages::mod_ui::source_label,
    theme::{self, Tone},
    widgets::{self, Inside},
};

impl ModInstallView {
    pub(super) fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = &self.item;
        let is_mod = item.mod_type == ModType::Mod;
        let picks_targets = self.file_id.is_none();
        let selected = self.selected_modpack(cx);
        let installed = selected
            .as_deref()
            .and_then(|modpack| item.installed_in(&modpack.mods))
            .map(|entry| entry.source.clone());
        let reinstall = installed.is_some();
        let modpack_name = selected.map(|modpack| modpack.name.clone());
        let installing = self.installing(cx);
        let can_install = !installing && self.request(cx).is_some();
        let showing_progress = installing || self.progress.download > 0;
        let note = installed.map(|installed_from| {
            let modpack = modpack_name.clone().unwrap_or_default();
            if installed_from == item.source {
                t_with("alreadyInstalledIn", &[("modpack", &modpack)])
            } else {
                t_with(
                    if is_mod {
                        "alreadyInstalledOtherProvider"
                    } else {
                        "alreadyHasPackFrom"
                    },
                    &[
                        ("modpack", &modpack),
                        ("source", &source_label(&installed_from)),
                    ],
                )
            }
        });
        let field = |label: &str, control: AnyElement| {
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
        let loading = matches!(self.pickers, Loadable::Idle | Loadable::Loading);
        let body = match &self.pickers {
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_4()
                .justify_center()
                .child(widgets::circular_progress("progress")),
            Loadable::Failed(error) => widgets::note(error.clone()),
            Loadable::Ready(_) => v_flex()
                .gap_3()
                .children(
                    self.render_sources(cx)
                        .map(|sources| field("source", sources.into_any_element())),
                )
                .children(
                    self.render_picked_file(cx)
                        .map(|file| field("chosenFile", file)),
                )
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
                .when(self.has_places(cx), |this| {
                    this.child(field(
                        "installedContentInstallTo",
                        picker(Select::new(&self.install_to)),
                    ))
                }),
        };
        let install_tone = if can_install {
            Tone::Positive
        } else {
            Tone::Control
        };
        let blocked = (!item.distributable).then(|| t("thirdPartyDownloadDisabled"));
        let notes = [blocked, self.misfit_note(cx)].into_iter().flatten();
        let strip = widgets::strip_below(
            notes
                .chain(self.needed_notes())
                .chain(note)
                .map(widgets::note),
            Inside::all(1.25),
            theme::radius_panel(),
        );
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .child({
                let ids: Vec<_> = self.records().map(|it| it.id.clone()).collect();
                let modpack = self.picked(cx).map(str::to_string);
                let button = widgets::wide_button(
                    "install",
                    install_tone,
                    match self.needed.downloads() {
                        0 | 1 if reinstall => t("reinstall"),
                        0 | 1 => t("download"),
                        mods if is_mod => t_count("downloadMods", mods, &[]),
                        files => t_count("downloadFiles", files, &[]),
                    },
                    MdIcon::Download,
                    cx,
                );
                opener(
                    button,
                    move |op: &ModOp| ids.iter().any(|id| op.downloads(id, modpack.as_deref())),
                    |this: &mut Self, _, cx| this.install(cx),
                    cx,
                )
                .flex_1()
                .map(widgets::disabled_when(!can_install))
            })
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
            });
        widgets::panel()
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .child(motion::arriving(body, "pickers", !loading, motion::PART))
            .when(showing_progress, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(widgets::progress_bar("downloaded", self.progress.download))
                        .child(widgets::progress_bar("installed", self.progress.install)),
                )
            })
            .map(|this| match strip {
                Some(strip) => this.child(strip.mt_1().pb_4().gap_3p5().child(buttons)),
                None => this.child(buttons.mt_1()),
            })
    }
}

fn picker<E: Styled + IntoElement>(select: E) -> AnyElement {
    theme::field(select)
        .h_10()
        .rounded(theme::radius_pill())
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .into_any_element()
}
