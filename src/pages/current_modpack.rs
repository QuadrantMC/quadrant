//! The Current modpack page: the applied modpack in a [`ModpackView`].

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{Icon, h_flex, scroll::ScrollableElement as _, v_flex};

use quadrant_core::modpacks::FREE_MODPACK;

use crate::{
    assets::MdIcon,
    i18n::t,
    loadable::Loadable,
    local_packs::{LocalPacks, Watch},
    motion::{PART, arriving},
    pages::{
        mod_ui::waiting,
        modpack_view::{Head, ModpackView},
        modpacks,
    },
    theme::Tone,
    widgets,
};

/// The user wants to choose a modpack, which the Apply page is for.
pub struct ChooseModpack;

pub struct CurrentModpackPage {
    packs: Entity<LocalPacks>,
    /// The applied modpack's view, kept while the same pack stays applied.
    view: Option<Entity<ModpackView>>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    _packs_changed: Subscription,
}

impl EventEmitter<ChooseModpack> for CurrentModpackPage {}

impl CurrentModpackPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let packs = LocalPacks::global(cx);
        let packs_changed = cx.observe_in(&packs, window, |this, _, window, cx| {
            this.show_applied(window, cx)
        });
        let mut page = Self {
            packs,
            view: None,
            watch: Some(LocalPacks::watch(cx)),
            _packs_changed: packs_changed,
        };
        page.show_applied(window, cx);
        page
    }

    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.replay_entrance(cx));
        }
        self.watch = Some(LocalPacks::watch(cx));
    }

    /// Once the page is hidden the folders needn't be watched for it, and the
    /// pack's upload panel closes.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
    }

    /// Points the view at the applied modpack, which it then follows by
    /// itself. Another pack gets a view of its own.
    fn show_applied(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The empty pack that stands in for none isn't the user's.
        let applied = self.packs.read(cx).applied();
        let applied = applied.filter(|pack| pack.name != FREE_MODPACK).cloned();
        if let Some(shown) = &self.view {
            let name = &shown.read(cx).modpack().name;
            if applied
                .as_ref()
                .is_some_and(|modpack| modpack.name == *name)
            {
                return;
            }
            shown.update(cx, |view, cx| view.close_uploads(cx));
        }
        self.view =
            applied.map(|modpack| cx.new(|cx| ModpackView::new(modpack, Head::Alone, window, cx)));
        cx.notify();
    }

    /// The applied modpack, once it is read.
    pub fn view(&self) -> Option<&Entity<ModpackView>> {
        self.view.as_ref()
    }

    /// The page while no modpack is applied. With `any` modpack here one can be
    /// chosen, else the first is to be made.
    fn render_none_applied(&self, any: bool, cx: &mut Context<Self>) -> AnyElement {
        let (hint, create) = if any {
            ("noneAppliedHint", Tone::Control)
        } else {
            ("noneAppliedNoModpacks", Tone::Positive)
        };
        let buttons = h_flex()
            .mt_6()
            .gap_2()
            .flex_wrap()
            .justify_center()
            .when(any, |this| {
                this.child(
                    widgets::pill_button(
                        "choose-modpack",
                        Tone::Primary,
                        t("chooseAModpack"),
                        None,
                        cx,
                    )
                    .debug_selector(|| "choose-modpack".into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChooseModpack))),
                )
            })
            .child(
                widgets::pill_button("create", create, t("newModpack"), None, cx)
                    .icon(Icon::new(MdIcon::Add).size_4())
                    .debug_selector(|| "create".into())
                    .on_click(|_, window, cx| modpacks::create(window, cx)),
            );
        v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex().size_full().justify_center().child(
                    widgets::empty_state(MdIcon::Description, t("noneApplied"), t(hint))
                        .debug_selector(|| "none-applied".into())
                        .child(buttons),
                ),
            )
            .into_any_element()
    }

    /// Focuses the applied modpack's mod search box.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.view() {
            view.update(cx, |view, cx| view.focus_search(window, cx));
        }
    }
}

impl Render for CurrentModpackPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let packs = self.packs.read(cx);
        let loading = matches!(packs.packs(), Loadable::Idle | Loadable::Loading);
        let page = v_flex().size_full();
        let page = match (&self.view, packs.packs()) {
            (Some(view), _) => page.child(view.clone()),
            (None, Loadable::Ready(_)) => {
                let any = packs.listed().next().is_some();
                page.child(self.render_none_applied(any, cx))
            }
            (None, Loadable::Failed(error)) => {
                let retry = widgets::try_again("retry", cx).mt_4();
                let retry = retry.on_click(|_, _, cx| LocalPacks::changed(cx));
                let failed = widgets::failed_state(error).child(retry);
                page.child(in_place_of_mods(failed.into_any_element()))
            }
            (None, Loadable::Idle | Loadable::Loading) => page.child(in_place_of_mods(
                widgets::circular_progress("progress").into_any_element(),
            )),
        };
        arriving(page, "page", !loading, PART)
    }
}

/// What stands where the mods will.
fn in_place_of_mods(content: AnyElement) -> impl IntoElement {
    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .child(div().p_4().child(waiting(content)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        installs::{ModOp, Running},
        ops::{InFlight, Op as _},
        snackbar, test_app,
    };
    use quadrant_core::models::{LocalModpack, ModLoader, ModSource};
    use quadrant_host::{QuadrantHost, QuadrantHostOptions};
    use std::{cell::Cell, rc::Rc};

    /// The page with Alpha applied, where identifying a file has just started.
    fn open_identifying(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<CurrentModpackPage>, gpui::VisualTestContext) {
        let folder = dir.join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("unknown.jar"), b"jar").unwrap();
        std::fs::write(
            folder.join("modConfigV2.json"),
            r#"{"modConfigVersion":"2","name":"Alpha","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        let (page, mut cx) = test_app::open(dir, cx, CurrentModpackPage::new);
        page.update(&mut cx, |page, cx| page.hidden(cx));
        apply("Alpha", &mut cx);
        cx.update(|_, cx| {
            let register = ModOp::Register {
                modpack: "Alpha".into(),
                id: "fixture-unknown".into(),
                source: ModSource::Online,
                download_url: "https://example.com/files/unknown.jar".into(),
            };
            assert!(InFlight::start(register, cx));
        });
        (page, cx)
    }

    /// Has the modpacks read as only `name`, applied.
    fn apply(name: &str, cx: &mut gpui::VisualTestContext) {
        let mut modpack =
            crate::pages::search::logic::tests::modpack(name, "1.21.1", ModLoader::Fabric);
        modpack.is_applied = true;
        found(Ok(vec![modpack]), cx);
    }

    fn found(read: anyhow::Result<Vec<LocalModpack>>, cx: &mut gpui::VisualTestContext) {
        cx.update(|_, cx| {
            LocalPacks::global(cx).update(cx, |packs, cx| packs.found(read, cx));
        });
    }

    #[gpui::test]
    fn a_change_to_another_pack_draws_nothing(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, CurrentModpackPage::new);
        page.update(&mut cx, |page, cx| page.hidden(cx));
        apply("Alpha", &mut cx);
        let drawn = Rc::new(Cell::new(false));
        let _drawn = cx.update(|_, cx| {
            let view = page.read(cx).view.clone().unwrap();
            let [first, second] = [drawn.clone(), drawn.clone()];
            [
                cx.observe(&page, move |_, _| first.set(true)),
                cx.observe(&view, move |_, _| second.set(true)),
            ]
        });
        let packs = cx.update(|_, cx| LocalPacks::global(cx));
        let alpha = packs.read_with(&cx, |packs, _| packs.applied().unwrap().as_ref().clone());
        let beta = crate::pages::search::logic::tests::modpack("Beta", "1.21.1", ModLoader::Fabric);
        found(Ok(vec![alpha, beta]), &mut cx);
        assert!(!drawn.get());
        apply("Beta", &mut cx);
        assert!(drawn.get());
    }

    #[gpui::test]
    fn the_page_comes_in_once_the_modpacks_are_read(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, CurrentModpackPage::new);
        page.update(&mut cx, |page, cx| page.hidden(cx));
        found(Ok(vec![]), &mut cx);
        let from = test_app::comes_in("none-applied", &mut cx);
        assert!((from - 8.).abs() < 1., "{from}");
    }

    #[gpui::test]
    fn there_is_no_modpack_to_choose_before_the_first(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, CurrentModpackPage::new);
        page.update(&mut cx, |page, cx| page.hidden(cx));
        let alpha =
            crate::pages::search::logic::tests::modpack("Alpha", "1.21.1", ModLoader::Fabric);
        for (packs, choice) in [(vec![], false), (vec![alpha], true)] {
            found(Ok(packs), &mut cx);
            cx.run_until_parked();
            assert!(cx.debug_bounds("create").is_some());
            assert_eq!(cx.debug_bounds("choose-modpack").is_some(), choice);
        }
        for (applied, none) in [("Alpha", false), (FREE_MODPACK, true)] {
            apply(applied, &mut cx);
            cx.run_until_parked();
            assert_eq!(cx.debug_bounds("none-applied").is_some(), none, "{applied}");
        }
        assert!(cx.debug_bounds("choose-modpack").is_none());
    }

    #[gpui::test]
    fn a_change_is_reported_after_its_pack_left_the_page(cx: &mut gpui::TestAppContext) {
        for unreadable in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (_, mut cx) = open_identifying(dir.path(), cx);
            if unreadable {
                found(Err(anyhow::anyhow!("unreadable")), &mut cx);
            } else {
                apply("Beta", &mut cx);
            }
            test_app::wait_for(&mut cx, "the result", |cx| {
                cx.update(|_, cx| snackbar::text(cx)) == Some(crate::i18n::t("modIdentified"))
            });
        }
    }

    #[gpui::test]
    fn a_pack_that_comes_back_still_shows_its_change(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_identifying(dir.path(), cx);
        apply("Beta", &mut cx);
        apply("Alpha", &mut cx);
        page.read_with(&cx, |page, cx| {
            let view = page.view.as_ref().unwrap();
            let running = view.read(cx).running("fixture-unknown", cx);
            assert_eq!(running, Some(Running::Register));
        });
    }

    /// Deletes and registers mods in a throwaway Minecraft folder through
    /// the same host calls the page makes.
    #[test]
    fn ops_change_the_applied_modpack() {
        let temp = tempfile::tempdir().unwrap();
        let mc = temp.path().join("mc");
        let mut options = QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(mc.clone());
        let host = QuadrantHost::new(options).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(host.create_modpack("Alpha".into(), "1.21.1".into(), ModLoader::Fabric))
            .unwrap();
        let folder = mc.join("modpacks/Alpha");
        std::fs::write(folder.join("unknown.jar"), b"jar").unwrap();
        let ids = || -> Vec<String> {
            let modpacks = runtime.block_on(host.get_modpacks(false)).unwrap();
            let alpha = modpacks.iter().find(|m| m.name == "Alpha").unwrap();
            alpha.mods.iter().map(|m| m.id.clone()).collect()
        };

        runtime
            .block_on(
                ModOp::Register {
                    modpack: "Alpha".into(),
                    id: "fixture-unknown".into(),
                    source: ModSource::Online,
                    download_url: "https://example.com/files/unknown.jar".into(),
                }
                .perform(host.clone()),
            )
            .unwrap();
        assert_eq!(ids(), ["fixture-unknown"]);

        runtime
            .block_on(
                ModOp::Delete {
                    modpack: "Alpha".into(),
                    id: "fixture-unknown".into(),
                }
                .perform(host.clone()),
            )
            .unwrap();
        assert!(ids().is_empty());
        assert!(!folder.join("unknown.jar").exists());
    }
}
