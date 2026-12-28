//! The list of modpacks: its toolbar with the search box, what a Quadrant
//! Share code typed there brings up, and a card per modpack.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Window, div, list, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{
    account::quadrant_sync::{Modpack, pair_modpacks},
    links::parse_share_code,
    models::LocalModpack,
    modpacks::listing_order,
};

use super::{
    Pack,
    cards::{Cards, OpenMods},
    cloud::CloudList,
    form,
    install::Installer,
    op::Op,
    pill,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    minecraft_versions::MinecraftVersions,
    ops::{self, InFlight, op_button},
    pages::{mod_grid::HintedList, modpack_view::Elsewhere},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Round},
};

/// About one modpack card, for the scrollbar until cards are measured.
const CARD_HINT: Pixels = px(260.);

pub struct ModpackList {
    pub(super) search: Entity<InputState>,
    local: Entity<LocalPacks>,
    pub(super) cloud: Entity<CloudList>,
    pub(super) cards: Cards,
    /// The local packs, the cloud packs or the search changed since `packs`
    /// and `rows` were made: pairing the packs is too slow for every frame.
    stale: bool,
    /// Every modpack in the list's order, whether the search finds it or not.
    packs: Vec<Pack>,
    /// What the list's items are, as of the last frame.
    rows: Vec<Row>,
    /// Virtualized: only the cards on screen are drawn.
    list: HintedList,
}

/// One item of the list.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Toolbar,
    /// The search reads as a Quadrant Share code.
    Banner(String),
    /// Why the Quadrant Sync packs may be missing or out of date.
    SyncFailed(SharedString),
    /// The list's only item while it loads, failed or is empty.
    Status,
    /// The card of the modpack at this place in `packs`. A card keeps its
    /// place in the list, and so the list its scroll position, when another
    /// modpack takes the place.
    Card(usize),
}

impl EventEmitter<OpenMods> for ModpackList {}

impl ModpackList {
    pub fn new(installer: Entity<Installer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("searchModpacksPlaceholder")));
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.relist(cx);
            }
        })
        .detach();
        // The search field's placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("searchModpacksPlaceholder"), window, cx)
            })
        })
        .detach();
        InFlight::<Op>::follow(cx);
        let local = LocalPacks::global(cx);
        cx.observe(&local, |this, _, cx| this.relist(cx)).detach();
        let cloud = cx.new(CloudList::new);
        cx.observe(&cloud, |this, _, cx| this.relist(cx)).detach();
        MinecraftVersions::refresh(cx);
        Self {
            search,
            local,
            cards: Cards::new(cloud.clone(), installer, cx),
            cloud,
            stale: true,
            packs: Vec::new(),
            rows: Vec::new(),
            list: HintedList::new(CARD_HINT),
        }
    }

    /// Has the next frame make the rows again.
    pub(super) fn relist(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Reads the modpacks and their Prism Launcher instances again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cards.prism.update(cx, |prism, cx| prism.refresh(cx));
        MinecraftVersions::refresh(cx);
        LocalPacks::changed(cx);
    }

    /// Lists the Prism Launcher instances and the cloud packs again as the
    /// page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.cards.prism.update(cx, |prism, cx| prism.refresh(cx));
        MinecraftVersions::refresh(cx);
        self.cloud.update(cx, |cloud, cx| cloud.revalidate(cx));
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Every modpack, a local one with its cloud copy, or none until the
    /// local ones are read.
    fn read_packs(&self, cx: &App) -> Vec<Pack> {
        let local = self.local.read(cx);
        if !matches!(local.packs(), Loadable::Ready(_)) {
            return Vec::new();
        }
        let mut locals: Vec<Arc<LocalModpack>> = local.listed().cloned().collect();
        locals.sort_by(|a, b| listing_order(a, b));
        pair_modpacks(locals, self.cloud.read(cx).packs().iter().cloned())
    }

    /// Where the local modpack `name` is besides this computer.
    pub fn elsewhere(&mut self, name: &str, cx: &App) -> Elsewhere {
        self.prepare(cx);
        let synced_at = self.packs.iter().find_map(|pack| match pack {
            Modpack::Both(local, cloud) if local.name == name => Some(cloud.record.synced_at()),
            _ => None,
        });
        Elsewhere {
            synced_at,
            prism: self.cards.prism.read(cx).applied_line(name),
        }
    }

    /// The toolbar, the share banner, a failed Sync listing, then the cards of
    /// the packs the search finds, or the one status item in their place.
    fn read_rows(&self, cx: &App) -> Vec<Row> {
        let query = self.search.read(cx).value();
        let mut rows = vec![Row::Toolbar];
        rows.extend(parse_share_code(&query).map(Row::Banner));
        rows.extend(self.cloud.read(cx).failed().cloned().map(Row::SyncFailed));
        let found = self.packs.iter().enumerate();
        let mut found = found
            .filter(|(_, pack)| pack.matches(&query))
            .map(|(place, _)| Row::Card(place))
            .peekable();
        if found.peek().is_none() {
            rows.push(Row::Status);
        }
        rows.extend(found);
        rows
    }

    /// Points the list at this frame's items, keeping the scroll position,
    /// and hints them again when gpui dropped their heights.
    fn prepare(&mut self, cx: &App) {
        if !self.stale && !self.list.stale() {
            return;
        }
        let rows = if std::mem::take(&mut self.stale) {
            self.packs = self.read_packs(cx);
            self.read_rows(cx)
        } else {
            self.rows.clone()
        };
        self.list.show(&mut self.rows, rows);
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix) {
            None => div().into_any_element(),
            // A list measures an item without its margins.
            Some(Row::Toolbar) => div().child(self.render_toolbar(cx)).into_any_element(),
            Some(Row::Banner(code)) => div()
                .child(render_share_banner(code.clone(), cx))
                .into_any_element(),
            Some(Row::SyncFailed(error)) => div()
                .mx_8()
                .debug_selector(|| "sync-failed".into())
                .child(widgets::warning_box(error.clone()))
                .into_any_element(),
            Some(Row::Status) => self.in_panel(ix, self.render_status(cx)),
            Some(&Row::Card(place)) => {
                let card = self.cards.render(place, &self.packs[place], cx);
                let last = ix + 1 == self.rows.len();
                let card = div().pt_5().when(last, |this| this.pb_5()).child(card);
                self.in_panel(ix, card.into_any_element())
            }
        }
    }

    /// The item at `ix` on the panel around the cards, of which it is a slice.
    fn in_panel(&self, ix: usize, content: AnyElement) -> AnyElement {
        let first = !matches!(self.rows[ix - 1], Row::Card(_));
        let last = ix + 1 == self.rows.len();
        div()
            .when(first, |this| this.pt_4())
            .when(last, |this| this.pb_4())
            .child(
                div()
                    .mx_6()
                    .bg(theme::palette().surface)
                    .when(first, |this| this.rounded_t(theme::radius_card()))
                    .when(last, |this| this.rounded_b(theme::radius_card()))
                    .child(content),
            )
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        h_flex()
            .flex_wrap()
            .mx_8()
            .my_4()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .flex_basis(rems(12.))
                    .min_w_0()
                    .child(pill(Input::new(&self.search).appearance(false)).px_4()),
            )
            .child(
                widgets::pill_button("create", Tone::Positive, t("createModpack"), None, cx)
                    .icon(Icon::new(MdIcon::Add).size_5())
                    .on_click(|_, window, cx| form::create(window, cx)),
            )
            .child(op_button(
                tool("clear", MdIcon::Clear, t("clear"), cx),
                Op::Clear,
                ops::start,
                cx,
            ))
            .child(
                tool("open-folder", MdIcon::Folder, t("openModpacksFolder"), cx)
                    .on_click(|_, _, cx| open_folder(cx)),
            )
            .child(
                tool("refresh", MdIcon::Refresh, t("reload"), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.refresh(cx);
                        this.cloud.update(cx, |cloud, cx| cloud.load(cx));
                    },
                )),
            )
    }

    /// The list's one item while it loads, failed or found nothing.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let content = match self.local.read(cx).packs() {
            Loadable::Idle | Loadable::Loading => {
                widgets::circular_progress("progress").into_any_element()
            }
            Loadable::Failed(error) => v_flex()
                .items_center()
                .gap_2()
                .child(error.clone())
                .child(
                    widgets::pill_button(
                        "retry",
                        Tone::Neutral,
                        t("tryAgain"),
                        Some(MdIcon::Refresh),
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
                .into_any_element(),
            Loadable::Ready(_) if self.packs.is_empty() => div()
                .debug_selector(|| "no-modpacks".into())
                .child(t("noModpacks"))
                .into_any_element(),
            Loadable::Ready(_) => {
                let query = self.search.read(cx).value();
                div()
                    .debug_selector(|| "no-match".into())
                    .child(t_with("noMatchingModpacks", &[("query", query.trim())]))
                    .into_any_element()
            }
        };
        h_flex()
            .debug_selector(|| "list-status".into())
            .p_8()
            .justify_center()
            .text_color(theme::palette().text_muted)
            .child(content)
            .into_any_element()
    }
}

impl Render for ModpackList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare(cx);
        div()
            .size_full()
            .relative()
            .child(
                list(
                    self.list.state.clone(),
                    cx.processor(|this, ix, _, cx| this.render_row(ix, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
    }
}

/// A round button of the toolbar.
fn tool(id: &'static str, icon: MdIcon, label: SharedString, cx: &App) -> Button {
    widgets::round_button(id, Tone::Control, icon, Round::Toolbar, cx)
        .debug_selector(|| id.into())
        .accessibility_label(label.clone())
        .tooltip(label)
}

fn open_folder(cx: &mut App) {
    let task = Backend::global(cx).run(cx, |host| async move {
        let folder = host.get_modpacks_folder()?;
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    });
    cx.spawn(async move |cx| {
        if let Ok(folder) = task.await {
            cx.update(|cx| cx.open_with_system(&folder));
        }
    })
    .detach();
}

/// The banner a Quadrant Share code in the search box brings up.
fn render_share_banner(code: String, cx: &mut App) -> impl IntoElement + use<> {
    let resolving = InFlight::global(cx)
        .read(cx)
        .any(|op| matches!(op, Op::ResolveShare(_)));
    let (tone, label) = match resolving {
        true => (Tone::Control, t("loadingMore")),
        false => (Tone::Positive, t("download")),
    };
    let detected = t_with("shareCodeDetected", &[("code", &code)]);
    let button = widgets::pill_button("share-download", tone, label, None, cx)
        .w_full()
        .mt_4()
        .on_click(move |_, _, cx| {
            InFlight::start(Op::ResolveShare(code.clone()), cx);
        });
    v_flex()
        .debug_selector(|| "share-banner".into())
        .mx_8()
        .mb_2()
        .p_4()
        .items_center()
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
        .font_weight(FontWeight::BOLD)
        .child(detected)
        .child(button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::ListOffset;
    use quadrant_core::models::ModLoader;

    #[gpui::test]
    fn another_order_of_the_modpacks_leaves_the_scroll_position(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (list, mut cx) = crate::test_app::open(dir.path(), cx, |window, cx| {
            let installer = cx.new(Installer::new);
            ModpackList::new(installer, window, cx)
        });
        let mut show = |applied: usize| {
            let packs = (0..20).map(|number| LocalModpack {
                name: format!("Pack {number:02}"),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
                unknown_mods: false,
                is_applied: number == applied,
                last_synced: 0,
                modpack_id: None,
                manifest_error: None,
            });
            let packs = Ok(packs.collect());
            cx.update(|_, cx| {
                LocalPacks::global(cx).update(cx, |local, cx| local.found(packs, cx));
            });
            cx.run_until_parked();
            list.update(&mut cx, |list, _| {
                let first = match &list.packs[0] {
                    Pack::Local(pack) => pack.name.clone(),
                    Pack::Cloud(_) | Pack::Both(..) => unreachable!(),
                };
                (first, list.list.state.clone())
            })
        };

        let (first, state) = show(0);
        assert_eq!(first, "Pack 00");
        let place = ListOffset {
            item_ix: 8,
            offset_in_item: px(30.),
        };
        state.scroll_to(place);
        let (first, state) = show(12);
        assert_eq!(first, "Pack 12", "the applied one comes first");
        let after = state.logical_scroll_top();
        assert_eq!(after.item_ix, place.item_ix);
        assert_eq!(after.offset_in_item, place.offset_in_item);
    }
}
