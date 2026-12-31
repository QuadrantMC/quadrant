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
    widgets,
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
                    "alreadyInstalledOtherProvider",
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
            Loadable::Failed(error) => div().child(error.clone()),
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
                .children(
                    self.install_to
                        .read(cx)
                        .select()
                        .map(|select| field("installedContentInstallTo", picker(select))),
                ),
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
            .child(motion::arriving(body, "pickers", !loading, motion::PART))
            .when(!item.distributable, |this| {
                this.child(widgets::warning_note(t("thirdPartyDownloadDisabled")))
            })
            .children(self.misfit_note(cx).map(widgets::warning_note))
            .children(self.needed_notes().into_iter().map(widgets::warning_note))
            .when_some(note, |this, note| this.child(widgets::warning_note(note)))
            .when(showing_progress, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(widgets::progress_bar("downloaded", self.progress.download))
                        .child(widgets::progress_bar("installed", self.progress.install)),
                )
            })
            .child(
                h_flex()
                    .mt_1()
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
                                mods => t_count("downloadMods", mods, &[]),
                            },
                            MdIcon::Download,
                            cx,
                        );
                        opener(
                            button,
                            move |op: &ModOp| {
                                ids.iter().any(|id| op.downloads(id, modpack.as_deref()))
                            },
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
                    }),
            )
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
