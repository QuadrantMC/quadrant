//! A Quadrant Share or Sync pack's mods: a header with its download, then the
//! mods' [`ModCards`], Online mods included. The header warns about the files
//! Quadrant can't verify and the mods that download from links.

use std::{collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::models::{CloudLink, InstalledModpack};

use super::{
    install::Installer,
    op::Op,
    review::{self, Review},
    sync_panel::SyncPanel,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    ops::InFlight,
    pages::{
        content_words,
        mod_cards::{ModCards, PackView},
        mod_ui::{ModCard, Offer},
        pack_server,
        pack_ui::{Back, Badge, about, back_button, cloud_date, facts, header_bar, header_notes},
    },
    report::{PackOrigin, REPORT_EMAIL, report_link},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// Where a shared pack was opened from.
pub enum Origin {
    /// The account's Quadrant Sync.
    Cloud(CloudLink),
    /// A Quadrant Share code.
    Share(String),
}

/// An open shared pack.
pub struct SharedPack {
    modpack: Rc<InstalledModpack>,
    origin: Origin,
    /// For a pack of the account's Quadrant Sync.
    sync_panel: Option<Entity<SyncPanel>>,
    review: Review,
    installer: Entity<Installer>,
    cards: ModCards,
    /// The read of the account's own uploads, which need no warning.
    _trusting: Task<()>,
}

impl EventEmitter<Back> for SharedPack {}

impl SharedPack {
    pub fn new(
        modpack: InstalledModpack,
        origin: Origin,
        sync_panel: Option<Entity<SyncPanel>>,
        installer: Entity<Installer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        InFlight::<Op>::follow(cx);
        cx.observe(&installer, |_, _, cx| cx.notify()).detach();
        let mods = ModCards::new(cards(&modpack), window, cx);
        Self {
            review: Review::of(&modpack.mods, &HashSet::new()),
            _trusting: trust_own_uploads(&modpack, cx),
            modpack: Rc::new(modpack),
            origin,
            sync_panel,
            installer,
            cards: mods,
        }
    }

    pub fn name(&self) -> SharedString {
        self.modpack.name.clone().into()
    }

    /// The id it has in the account's Quadrant Sync, if it is from there.
    pub fn synced_as(&self) -> Option<&str> {
        match &self.origin {
            Origin::Cloud(link) => Some(&link.modpack_id),
            Origin::Share(_) => None,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.modpack.mods.is_empty() {
            self.cards.focus_search(window, cx);
        }
    }
}

impl PackView for SharedPack {
    fn mod_cards(&self) -> &ModCards {
        &self.cards
    }

    /// The header bar with a way back to the list and the download, then the
    /// search box.
    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let modpack = &self.modpack;
        let (link, share_code) = match &self.origin {
            Origin::Cloud(link) => (Some(link), None),
            Origin::Share(code) => (None, Some(code.as_str())),
        };
        let badges = link.map(|_| [Badge::Cloud, Badge::Synced].map(Badge::element));
        let about = about(
            &modpack.name,
            facts(modpack.mod_loader, &modpack.version, Some(&modpack.mods)),
            badges.into_iter().flatten(),
            link.map(|link| cloud_date(link.synced_at)),
        );
        let download = Installer::button(
            &self.installer,
            "shared-download",
            t("download"),
            modpack.clone(),
            &modpack.name,
            link.cloned(),
            cx,
        )
        .debug_selector(|| "shared-download".into());
        let draft = report_link(
            modpack,
            PackOrigin {
                share_code,
                sync_id: link.map(|link| link.modpack_id.as_str()),
            },
        );
        let report = widgets::pill_button(
            "shared-report",
            Tone::Control,
            t("reportContent"),
            Some(MdIcon::Flag),
            cx,
        )
        .debug_selector(|| "shared-report".into())
        .on_click(move |_, _, cx| {
            cx.open_url(&draft);
            // Named on screen too: without an email app the link opens nothing.
            snackbar::show(
                cx,
                SnackbarKind::Neutral,
                t_with("reportContentSent", &[("email", REPORT_EMAIL)]),
            );
        });
        let tally = self.cards.tally();
        let header = header_bar(
            Some(back_button("backToModpacks", cx)),
            about,
            [download, report],
        )
        .debug_selector(|| "shared-header".into())
        .when(tally.pending > 0, |this| {
            let text = match content_words::has_packs(&modpack.mods) {
                true => "loadingFiles",
                false => "loadingMods",
            };
            this.child(loading_status(text, tally.found, tally.asked))
        })
        .children(pack_server::received(modpack.server.as_ref(), cx).map(|server| server.pt_4()))
        .children(header_notes(review::warnings(
            "shared-review",
            &self.review,
        )));
        let below = v_flex()
            .w_full()
            .children(self.sync_panel.clone())
            .when(!modpack.mods.is_empty(), |this| {
                this.child(self.cards.search_bar(self.cards.counts(), cx))
            });
        v_flex()
            .w_full()
            .child(header)
            .child(below)
            .into_any_element()
    }

    fn empty(&self, _: &Window, cx: &mut Context<Self>) -> AnyElement {
        // A mod still being asked about may turn out to match.
        if self.modpack.mods.is_empty() || self.cards.tally().pending > 0 {
            return div().into_any_element();
        }
        self.cards.no_match(cx)
    }
}

impl Render for SharedPack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.cards.render(window, cx)
    }
}

/// Reviews `modpack` again once it is known which of its uploads are the
/// account's own.
fn trust_own_uploads(modpack: &InstalledModpack, cx: &mut Context<SharedPack>) -> Task<()> {
    if !review::has_uploaded_mods(&modpack.mods) {
        return Task::ready(());
    }
    let own_uploads = Backend::global(cx).run(cx, |host| async move {
        Ok(host.account().own_upload_hashes().await)
    });
    cx.spawn(async move |this, cx| {
        let own_uploads = own_uploads.await.unwrap_or_default();
        let _ = this.update(cx, |this, cx| {
            this.review = Review::of(&this.modpack.mods, &own_uploads);
            cx.notify();
        });
    })
}

/// The pack's mods as cards that only open in the web, then its resource packs
/// and its shaders.
fn cards(modpack: &InstalledModpack) -> Vec<ModCard> {
    let mut entries: Vec<_> = modpack.mods.iter().collect();
    entries.sort_by_key(|entry| content_words::place_of(content_words::kind_of(entry)));
    entries
        .into_iter()
        .map(|installed| ModCard::installed(installed, Offer::Nothing))
        .collect()
}

/// "Loading mods… 3 / 12" under the header while providers are still being
/// asked.
fn loading_status(text: &str, loaded: usize, total: usize) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "loading-mods".into())
        .mt_4()
        .items_center()
        .gap_3()
        .text_sm()
        .text_color(theme::palette().text_soft)
        .child(widgets::spinner())
        .child(t_with(
            text,
            &[
                ("loaded", &loaded.to_string()),
                ("total", &total.to_string()),
            ],
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource, ModType};

    fn pack(name: &str, mods: Vec<InstalledMod>) -> InstalledModpack {
        InstalledModpack {
            mod_config_version: "2".into(),
            quadrant_version: String::new(),
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::NeoForge,
            mods,
            server: None,
        }
    }

    #[test]
    fn a_shared_packs_cards_only_open_in_the_web() {
        let mods = [ModSource::Modrinth, ModSource::Online].map(|source| {
            InstalledMod::minimal("sodium".into(), source, "https://example.com/a.jar".into())
        });
        let cards = cards(&pack("Alpha", mods.to_vec()));
        assert_eq!(cards.len(), 2);
        let nothing = |card: &ModCard| matches!(card.offer, Offer::Nothing);
        assert!(cards.iter().all(nothing));
    }

    #[gpui::test]
    fn a_shared_packs_resource_packs_and_shaders_say_what_they_are(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        let dir = tempfile::tempdir().unwrap();
        let entry = |id: &str, mod_type: ModType| InstalledMod {
            mod_type: mod_type.into(),
            ..InstalledMod::minimal(
                id.into(),
                ModSource::Online,
                format!("https://example.com/{id}"),
            )
        };
        let mods = vec![
            entry("glow", ModType::ShaderPack),
            entry("look", ModType::ResourcePack),
            entry("sodium", ModType::Mod),
        ];
        let ids: Vec<_> = cards(&pack("Alpha", mods.clone()))
            .iter()
            .map(|card| card.project.id.clone())
            .collect();
        assert_eq!(ids, ["sodium", "look", "glow"]);
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let origin = Origin::Share("1234567".into());
            let installer = cx.new(Installer::new);
            SharedPack::new(pack("Alpha", mods), origin, None, installer, window, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(1000.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("mod-kind-look").is_some());
        assert!(cx.debug_bounds("mod-kind-glow").is_some());
        assert!(cx.debug_bounds("mod-kind-sodium").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_packs_actions_stay_in_its_header() {
        use gpui::{AppContext as _, px, size};

        crate::test_app::at_every_size(|locale, page_width| {
            for name in ["Alpha", "Better Minecraft Plus Extended"] {
                let dir = tempfile::tempdir().unwrap();
                let mut cx = crate::test_app::with_real_text();
                let (_, mut cx) = crate::test_app::open(dir.path(), &mut cx, |window, cx| {
                    let origin = Origin::Share("1234567".into());
                    let installer = cx.new(Installer::new);
                    SharedPack::new(pack(name, Vec::new()), origin, None, installer, window, cx)
                });
                cx.simulate_resize(size(page_width, px(500.)));
                cx.run_until_parked();
                let header = cx.debug_bounds("shared-header").unwrap();
                assert!(header.right() <= page_width, "{locale:?}: {header:?}");
                for action in ["shared-download", "shared-report"] {
                    let action = cx.debug_bounds(action).unwrap();
                    assert!(
                        header.left() <= action.left() && action.right() <= header.right(),
                        "{locale:?} {page_width} {name}: {action:?} leaves {header:?}"
                    );
                }
            }
        });
    }
}
