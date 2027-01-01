//! What the install page shows of the mod: the details panel and the cards of
//! its dependencies.

use std::rc::Rc;

use gpui::{
    App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, StatefulInteractiveElement as _, Styled as _, StyledImage as _, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::{
    models::ModSource,
    providers::{DependencyKind, FileQuery, Project},
};

use super::{InstallViewEvent, ModInstallView, OpenInstall, OpenedFrom};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{compact_count, t, t_with},
    loadable::Loadable,
    motion::CardId,
    pages::{
        heart, mod_grid,
        mod_ui::{
            self, CardPress, CardStatus, ModCard, Offer, OnCardPress, opening_card, source_label,
            type_key,
        },
    },
    prefs::Prefs,
    remote_images,
    theme::{self, Colors},
    widgets,
};

/// What the providers say about a mod beside its own record.
pub(super) struct Details {
    owners: Vec<String>,
    deps: Vec<ModCard>,
}

/// `list`'s answer, or nothing when it fails, so one failed request doesn't
/// take the other's answer with it.
async fn or_none<T>(what: &str, list: impl Future<Output = anyhow::Result<Vec<T>>>) -> Vec<T> {
    list.await.unwrap_or_else(|error| {
        log::warn!("Couldn't list the mod's {what}: {error:#}");
        Vec::new()
    })
}

impl ModInstallView {
    pub(super) fn load_details(&mut self, cx: &mut Context<Self>) {
        let source = self.item.source.clone();
        let id = self.item.id.clone();
        let asked = id.clone();
        let task = Backend::global(cx).run(cx, move |_| async move {
            let provider = source.provider()?;
            let related = provider.related(&id, None, FileQuery::default());
            let (owners, mut related) = futures::join!(
                or_none("owners", provider.owners(&id)),
                or_none("dependencies", related),
            );
            related.retain(|it| it.kind != DependencyKind::Incompatible);
            Ok((owners, related))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.item.id != asked {
                    return;
                }
                this.details = Loadable::from_result(result.map(|(owners, deps)| {
                    Details {
                        owners,
                        deps: deps
                            .into_iter()
                            .map(|dep| ModCard::new(dep.project, Offer::Install))
                            .collect(),
                    }
                }));
                this.entrance.play(0);
                cx.notify();
            });
        })
        .detach();
    }

    /// How a dependency's card is drawn.
    fn dependency_status(&self, dep: &Project, cx: &App) -> CardStatus {
        let modpack = self.selected_modpack(cx);
        let modpack = modpack.as_deref();
        let into = modpack.map(|modpack| modpack.name.as_str());
        CardStatus {
            installed: modpack.is_some_and(|modpack| dep.installed_in(&modpack.mods).is_some()),
            running: self.installs.read(cx).running(&dep.id, into, cx),
            ..CardStatus::default()
        }
    }

    /// The details panel; without its background while `revealed`, when
    /// the reveal paints it.
    pub(super) fn render_details(&self, window_width: Pixels, cx: &mut Context<Self>) -> Div {
        let item = &self.item;
        let round_icon = Prefs::global(cx).clip_icons;
        let records = std::iter::once(&self.item).chain(&self.twin);
        let heart = heart::beside_name(records.cloned().collect(), cx);
        let source = source_label(&item.source);
        let type_key = type_key(&item.mod_type);
        let p = theme::palette();
        let chip_colors = Colors::new(p.control, p.control_hover, p.text_badge);
        let owners = match &self.details {
            Loadable::Ready(details) => details.owners.clone(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => Vec::new(),
        };
        widgets::panel()
            .debug_selector(|| "install-details".into())
            .p_5()
            .min_w_0()
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(mod_ui::mod_icon(
                        &item.mod_icon_url,
                        &item.name,
                        rems(4.),
                        round_icon,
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
                                        let site = item.source.site();
                                        let url = site
                                            .map(|site| site.user_url(&owner))
                                            .unwrap_or_default();
                                        let chip = h_flex()
                                            .id(("owner", index))
                                            .h_7()
                                            .px_2p5()
                                            .gap_1()
                                            .items_center()
                                            .rounded(theme::radius_pill())
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD);
                                        widgets::glow(chip, chip_colors)
                                            .raised()
                                            .child(Icon::new(MdIcon::Person).size_3p5())
                                            .child(owner)
                                            .on_click(move |_, _, cx| {
                                                crate::web::open_external(&url, cx)
                                            })
                                    }),
                                ))
                            }),
                    )
                    .children(heart),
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
                                .rounded(theme::radius_tile())
                                .bg(theme::palette().card)
                                .cursor_pointer()
                                .on_click(move |_, _, cx| crate::web::open_external(&open, cx))
                                .child(remote_images::img(url, |shot, share| {
                                    div().size_full().children(shot.map(|shot| {
                                        shot.size_full()
                                            .rounded(theme::radius_tile())
                                            .object_fit(gpui::ObjectFit::Cover)
                                            .opacity(share)
                                    }))
                                }))
                        })),
                )
            })
    }

    fn open_dependency(&self, card: &ModCard, cx: &mut Context<Self>) {
        cx.emit(InstallViewEvent::Open(OpenInstall {
            item: card.project.clone(),
            twin: card.twin.clone(),
            keeps_source: false,
            target: self.explicit_target.clone(),
            location: self.opener_location.clone(),
            wanted: Default::default(),
            from: OpenedFrom::Card(CardId::of(card.project.id.clone(), cx)),
        }))
    }

    /// Opens the first dependency out of its card, and answers whether there
    /// is one.
    #[cfg(feature = "screenshot")]
    pub fn open_first_dependency(&self, cx: &mut Context<Self>) -> bool {
        let first = match &self.details {
            Loadable::Ready(details) => details.deps.first(),
            _ => None,
        };
        if let Some(card) = first {
            self.open_dependency(card, cx);
        }
        first.is_some()
    }

    /// What it names, while it goes into no modpack that could have them or
    /// lack them.
    pub(super) fn render_deps(
        &self,
        window_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let Loadable::Ready(Details { deps, .. }) = &self.details else {
            return None;
        };
        if deps.is_empty() || self.goes_into_pack(cx) {
            return None;
        }
        let on_press: OnCardPress<Self> = Rc::new(|this, press, card, _, cx| match press {
            CardPress::Primary(_) | CardPress::Open => this.open_dependency(card, cx),
        });
        let cards: Vec<_> = deps
            .iter()
            .enumerate()
            .map(|(index, dep)| {
                let status = self.dependency_status(&dep.project, cx);
                let entrance = (&self.entrance, index);
                opening_card(index, dep, status, None, on_press.clone(), entrance, cx)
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
}

fn count_badge(count: usize) -> impl IntoElement {
    div()
        .min_w_5()
        .h_5()
        .px_1p5()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_pill())
        .bg(theme::palette().primary)
        .text_color(theme::palette().on_primary)
        .text_size(rems(11. / theme::FONT_SIZE))
        .child(count.to_string())
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{InstalledMod, ModLoader};

    use super::*;
    use crate::{
        installs::{InstallRequest, ModOp, Progress, Running},
        local_packs::LocalPacks,
        ops::InFlight,
        pages::{
            mod_install::{choices::tests::offer_offline, tests::opened},
            search::logic::tests::{modpack, result},
        },
        test_app,
    };

    #[gpui::test]
    fn the_dependencies_come_in_once_they_are_known(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mod_named = |name| result(name, ModSource::Online, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(mod_named("Iris")), window, cx)
        });
        test_app::wait_for(&mut cx, "the mod's details", |cx| {
            view.read_with(cx, |view, _| !matches!(view.details, Loadable::Loading))
        });
        test_app::at_rest(&mut cx);
        view.update(&mut cx, |view, cx| {
            let deps =
                ["Sodium", "Indium"].map(|name| ModCard::new(mod_named(name), Offer::Install));
            view.details = Loadable::Ready(Details {
                owners: Vec::new(),
                deps: deps.into(),
            });
            view.entrance.play(0);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(test_app::comes_in("mod-Sodium-id", &mut cx), 24.);
    }

    #[gpui::test]
    fn a_dependencys_card_follows_its_install(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let iris = result("Iris", ModSource::Online, 0, "");
        let sodium = result("Sodium", ModSource::Online, 0, "");
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(iris), window, cx)
        });
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Fabric))
            .unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));
        test_app::wait_for(&mut cx, "the modpack", |cx| {
            view.read_with(cx, |view, cx| view.packs.read(cx).named("Alpha").is_some())
        });
        let status = |view: &ModInstallView, cx: &App| view.dependency_status(&sodium, cx);
        view.update_in(&mut cx, |view, window, cx| {
            offer_offline(view, window, cx);
            assert!(!status(view, cx).installed);
            let install =
                InstallRequest::into_target(&sodium, &view.selected_modpack(cx).unwrap(), None);
            InFlight::start(ModOp::Install(install), cx);
            let shown = status(view, cx).running;
            assert_eq!(shown, Some(Running::Download(Progress::default())));
        });
        let jar = "https://example.com/sodium.jar".to_string();
        let entry = InstalledMod::minimal(sodium.id.clone(), ModSource::Online, jar);
        runtime
            .block_on(host.register_mod(entry, "Alpha".into()))
            .unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));
        test_app::wait_for(&mut cx, "the dependency's new state", |cx| {
            view.read_with(cx, |view, cx| status(view, cx).installed)
        });
        cx.update(|_, cx| {
            let beta = modpack("Beta", "1.21.1", ModLoader::Fabric);
            LocalPacks::global(cx).update(cx, |packs, cx| packs.found(Ok(vec![beta]), cx));
        });
        let picked = view.read_with(&cx, |view, cx| {
            view.modpack.read(cx).selected_value().cloned()
        });
        assert_eq!(picked, None, "it was deleted");
    }
}
