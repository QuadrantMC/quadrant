//! The Current modpack page: the applied modpack in a [`ModpackView`], after
//! `CurrentModpackPage` in the desktop app.

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};

use crate::{
    loadable::Loadable,
    local_packs::{LocalPacks, Watch},
    pages::{mod_ui::waiting, modpack_view::ModpackView},
    widgets,
};

pub struct CurrentModpackPage {
    packs: Entity<LocalPacks>,
    /// The applied modpack's view, kept while the same pack stays applied.
    view: Option<Entity<ModpackView>>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    _packs_changed: Subscription,
}

impl CurrentModpackPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let packs = LocalPacks::global(cx);
        let packs_changed = cx.observe(&packs, |this: &mut Self, _, cx| this.show_applied(cx));
        let mut page = Self {
            packs,
            view: None,
            watch: Some(LocalPacks::watch(cx)),
            _packs_changed: packs_changed,
        };
        page.show_applied(cx);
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
    fn show_applied(&mut self, cx: &mut Context<Self>) {
        let applied = self.packs.read(cx).applied().cloned();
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
        self.view = applied.map(|modpack| cx.new(|cx| ModpackView::new(modpack, false, cx)));
        cx.notify();
    }

    /// The applied modpack, once it is read.
    pub fn view(&self) -> Option<&Entity<ModpackView>> {
        self.view.as_ref()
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
        if let Some(view) = &self.view {
            return div().size_full().child(view.clone()).into_any_element();
        }
        let content = match self.packs.read(cx).packs() {
            Loadable::Idle | Loadable::Loading => {
                waiting(widgets::circular_progress("progress").into_any_element())
            }
            Loadable::Failed(error) => waiting(error.clone().into_any_element()),
            Loadable::Ready(_) => div().child("-").into_any_element(),
        };
        v_flex()
            .size_full()
            .overflow_y_scrollbar()
            .child(div().p_4().child(content))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        installs::{ModOp, Running},
        ops::{InFlight, Op as _},
        pages::modpack_view::{installed_card, installed_cards, summary},
        snackbar, test_app,
    };
    use quadrant_core::{
        mc_mod::{ModType, UniversalModFile},
        models::{InstalledMod, LocalModpack, ModLoader, ModSource},
    };
    use quadrant_host::{QuadrantHost, QuadrantHostOptions};
    use std::{cell::Cell, rc::Rc};

    fn installed(id: &str, name: &str, downloads: i64) -> InstalledMod {
        let mut entry = InstalledMod::minimal(
            id.into(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/{name}.jar"),
        );
        entry.name = name.into();
        entry.slug = name.to_lowercase();
        entry.mod_type = ModType::Mod;
        entry.download_count = downloads;
        entry
    }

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
        let (page, mut cx) = test_app::open(dir, cx, |_, cx| CurrentModpackPage::new(cx));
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
        let (page, mut cx) = test_app::open(dir.path(), cx, |_, cx| CurrentModpackPage::new(cx));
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
            let shown = view.read(cx).status("fixture-unknown", cx);
            assert_eq!(shown.running, Some(Running::Register));
        });
    }

    #[test]
    fn cards_come_from_the_manifest_most_downloaded_first() {
        let mut pack =
            crate::pages::search::logic::tests::modpack("Alpha", "1.21.1", ModLoader::Fabric);
        pack.mods = vec![installed("a", "Lithium", 10), installed("b", "Sodium", 99)];
        let cards = installed_cards(&pack);
        assert_eq!(cards[0].name, "Sodium");
        assert_eq!(cards[0].url, "https://modrinth.com/mod/sodium");
        assert!(cards[0].deleteable && !cards[0].downloadable);
        assert_eq!(cards[0].modpack.as_deref(), Some("Alpha"));
        assert_eq!(summary(&pack, 2), "Alpha | Fabric | 1.21.1 | 2 Mod(s)");
    }

    #[test]
    fn a_provider_record_keeps_the_cards_own_actions() {
        let card = installed_card(&installed("a", "Iris", 3), "Alpha");
        let mut record = card.clone();
        record.name = "Iris Shaders".into();
        record.download_count = 9_000_000;
        record.deleteable = false;
        record.modpack = Some(String::new());
        let shown = crate::pages::modpack_view::with_record(&card, Some(&record));
        assert_eq!(shown.name, "Iris Shaders");
        assert_eq!(shown.download_count, 9_000_000);
        assert!(shown.deleteable);
        assert_eq!(shown.modpack.as_deref(), Some("Alpha"));
    }

    #[test]
    fn an_update_needs_a_file() {
        let mut card = installed_card(&installed("a", "Iris", 0), "Alpha");
        assert!(ModOp::update("Alpha", &card).is_none());
        card.new_version = Some(UniversalModFile {
            id: None,
            file_name: "iris.jar".into(),
            download_url: "https://cdn.modrinth.com/iris.jar".into(),
            sha1: String::new(),
            sha512: None,
            size: 0,
        });
        assert!(matches!(
            ModOp::update("Alpha", &card),
            Some(ModOp::Update { .. })
        ));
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
