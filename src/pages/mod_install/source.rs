//! Which provider the install page takes the mod from, when both have it.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _,
};
use gpui_component::h_flex;
use quadrant_core::{
    providers::{Project, Provider},
    twins::prefers_twin,
};

use super::ModInstallView;
use crate::{backend::Backend, loadable::Loadable, pages::search::controls::source_toggle, theme};

impl ModInstallView {
    /// The page's mod as each provider that has it knows it, its own first.
    pub(super) fn records(&self) -> impl Iterator<Item = &Project> {
        std::iter::once(&self.item)
            .chain(&self.twin)
            .map(|it| &**it)
    }

    /// Looks for the mod on the other provider, unless the opener had it from
    /// there too, and turns to that when the settings prefer it.
    pub(super) fn load_twin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.twin.is_some() {
            return;
        }
        let item = self.item.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let twin = host.find_twin(&item).await?;
            Ok((twin, host.enabled_providers()?.first().copied()))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((Some(twin), preferred)) => this.twin_found(twin, preferred, window, cx),
                Ok((None, _)) => {}
                Err(error) => log::warn!("Couldn't look for the mod elsewhere: {error:#}"),
            });
        })
        .detach();
    }

    pub(super) fn twin_found(
        &mut self,
        twin: Project,
        preferred: Option<Provider>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let turn = !self.keeps_source
            && self.files.picked().is_none()
            && !self.installing(cx)
            && prefers_twin(&self.item, &twin, preferred);
        self.twin = Some(twin.into());
        if turn {
            self.turn_to_twin(window, cx);
        }
        cx.notify();
    }

    /// Takes the mod from the other provider from now on.
    fn turn_to_twin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(twin) = self.twin.take() else {
            return;
        };
        self.twin = Some(std::mem::replace(&mut self.item, twin));
        // Both are of the provider that was left.
        self.file_id = None;
        self.files.pick(None);
        self.needed.forget_extras();
        self.details = Loadable::Loading;
        self.load_details(cx);
        if matches!(self.pickers, Loadable::Ready(()))
            && let Some(loader) = self.loader.read(cx).selected_value().copied()
        {
            self.offer_loaders(loader, window, cx);
        }
        self.target_changed(cx);
        cx.notify();
    }

    /// Takes the mod from `provider` and nowhere else, as the user asked.
    pub(super) fn pick_source(
        &mut self,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.installing(cx) {
            return;
        }
        self.keeps_source = true;
        if self.item.source.site() != Some(provider) {
            self.turn_to_twin(window, cx);
        }
        cx.notify();
    }

    /// The providers to pick from, when there are two.
    pub(super) fn render_sources(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.twin.as_ref()?;
        let installing = self.installing(cx);
        let mut providers: Vec<_> = self
            .records()
            .filter_map(|record| record.source.site())
            .collect();
        // They keep their places whichever is picked.
        providers.sort_by_key(|provider| provider.label());
        let picked = self.item.source.site();
        Some(
            h_flex()
                .gap_2()
                .children(providers.into_iter().map(|provider| {
                    let dot = match provider {
                        Provider::CurseForge => theme::CURSEFORGE_DOT,
                        Provider::Modrinth => theme::MODRINTH_DOT,
                    };
                    source_toggle(
                        provider.label(),
                        provider.label(),
                        dot,
                        picked == Some(provider),
                        installing && picked != Some(provider),
                    )
                    .debug_selector(|| format!("from-{}", provider.label()))
                    .when(!installing, |this| {
                        this.on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_source(provider, window, cx)
                        }))
                    })
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        install::FileChoice,
        models::{ModLoader, ModSource},
    };

    use super::*;
    use crate::{
        pages::{
            mod_install::{OpenInstall, OpenedFrom, choices::tests::offer_offline, tests::opened},
            mod_ui::tests::file,
            search::logic::tests::{modpack, result},
        },
        test_app,
    };

    #[gpui::test]
    fn the_page_turns_to_the_preferred_provider_until_one_is_picked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        // No mod can have this id or slug, so nobody is asked about it.
        let sodium = |source| Project {
            id: "..".into(),
            slug: String::new(),
            ..result("Sodium", source, 0, "")
        };
        let from_card = OpenInstall {
            from: OpenedFrom::Card(Default::default()),
            keeps_source: false,
            ..opened(sodium(ModSource::CurseForge))
        };
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(from_card, window, cx)
        });
        view.update_in(&mut cx, |view, window, cx| {
            let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
            view.packs
                .update(cx, |packs, cx| packs.found(Ok(vec![alpha]), cx));
            offer_offline(view, window, cx);
            let from = |view: &ModInstallView, cx: &gpui::App| {
                let request = view.request(cx).expect("it can be installed");
                (request.source, request.file)
            };

            let modrinth = Some(Provider::Modrinth);
            view.twin_found(sodium(ModSource::Modrinth), modrinth, window, cx);
            let (source, file_choice) = from(view, cx);
            assert_eq!(source, ModSource::Modrinth);
            let FileChoice::Newest { record, .. } = file_choice else {
                panic!("no file is picked");
            };
            assert!(record.is_some(), "the other provider may have it instead");

            view.files.pick(Some(file("1").into()));
            assert_eq!(from(view, cx).1, FileChoice::Exact("1".into()));

            view.pick_source(Provider::CurseForge, window, cx);
            let (source, file_choice) = from(view, cx);
            assert_eq!(source, ModSource::CurseForge);
            let FileChoice::Newest { record, .. } = file_choice else {
                panic!("the picked file was Modrinth's");
            };
            assert_eq!(record, None, "from CurseForge and nowhere else");
        });
    }

    #[gpui::test]
    fn a_link_keeps_the_provider_it_names(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let linked = Project {
            id: "..".into(),
            slug: String::new(),
            ..result("Sodium", ModSource::CurseForge, 0, "")
        };
        let twin = Project {
            source: ModSource::Modrinth,
            ..linked.clone()
        };
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(linked), window, cx)
        });
        view.update_in(&mut cx, |view, window, cx| {
            view.twin_found(twin, Some(Provider::Modrinth), window, cx);
            assert_eq!(view.item.source, ModSource::CurseForge);
            assert_eq!(view.records().count(), 2, "Modrinth can be picked");
        });
    }
}
