//! One local modpack's mods, after the desktop app's `ModpackView`: the
//! Current modpack page shows the applied pack in it, and a pack's Details
//! on the Apply page opens it. A header with the pack's summary, the update
//! check and the unknown file identification, then a card per mod. Each
//! card shows what the manifest records until Modrinth or CurseForge answers
//! for it through the [`ModCatalog`].

use std::{collections::HashMap, rc::Rc};

use chrono::{Local, TimeZone as _};
use futures::{StreamExt as _, stream};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, list,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    tooltip::Tooltip,
    v_flex,
};
use quadrant_core::{
    account::id::AccountInfo,
    mc_mod::{GetModArgs, Mod, ModType, UniversalModFile},
    models::{InstalledMod, LocalModpack, ModSource},
};
use quadrant_host::{QuadrantHost, get_mod_url};

use crate::{
    assets::MdIcon,
    backend::Backend,
    events::{ModStage, watch_mod_progress},
    i18n::{describe, t, t_with},
    loadable::Loadable,
    mod_catalog::{CONCURRENCY, ModCatalog, ModKey},
    motion::{self, CardEntrance},
    pages::{
        mod_grid::{self, CardSlot, GridList, Item, RowHeights, Rows, Shape},
        mod_ui::{CardPress, CardStatus, OnCardPress, Primary, card_key, mod_card, waiting},
        mod_uploads::{PackChanged, UnknownModUploads},
    },
    prefs::Prefs,
    session::Session,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// About one row of cards, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(190.);

/// A change to one mod of the modpack. Changes to different mods run side by
/// side; a mod with a change running takes no other until it finishes.
#[derive(Clone, Debug)]
pub enum Op {
    Delete {
        modpack: String,
        id: String,
    },
    /// Installs the newer file an update check found.
    Update {
        modpack: String,
        id: String,
        source: ModSource,
        mod_type: ModType,
        file: UniversalModFile,
    },
    /// Records an unknown file as the mod the user picked for it.
    Register {
        modpack: String,
        id: String,
        source: ModSource,
        download_url: String,
    },
}

impl Op {
    /// The update an update check's result offers, if it has a file.
    pub fn update(modpack: &str, item: &Mod) -> Option<Self> {
        Some(Op::Update {
            modpack: modpack.to_string(),
            id: item.id.clone(),
            source: item.source.clone(),
            mod_type: item.mod_type,
            file: item.new_version.clone()?,
        })
    }

    pub async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        match self {
            Op::Delete { modpack, id } => host.delete_mod(modpack, id).await,
            Op::Update {
                modpack,
                id,
                source,
                mod_type,
                file,
            } => {
                host.install_remote_file(file, mod_type, Some(modpack), source, id)
                    .await
            }
            Op::Register {
                modpack,
                id,
                source,
                download_url,
            } => {
                host.register_mod(InstalledMod::minimal(id, source, download_url), modpack)
                    .await
            }
        }
    }

    fn id(&self) -> &str {
        match self {
            Op::Delete { id, .. } | Op::Update { id, .. } | Op::Register { id, .. } => id,
        }
    }

    fn done_text(&self) -> SharedString {
        match self {
            Op::Delete { .. } => t("modDeleted"),
            Op::Update { .. } => t("downloadSuccess"),
            Op::Register { .. } => t("modIdentified"),
        }
    }
}

/// What the view lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Mods,
    Updates,
    Identify,
    /// The unknown jars, to upload to Quadrant.
    Uploads,
}

/// An unknown file and the mods it may be.
#[derive(Clone, Debug)]
pub struct Unknown {
    pub file_name: String,
    pub proposals: Vec<Mod>,
}

/// An installed mod as a card, from what its manifest entry records: what
/// the card shows until its provider answers.
pub fn installed_card(installed: &InstalledMod, modpack: &str) -> Mod {
    let mod_type = ModType::from(installed.mod_type.clone());
    let mod_type = if mod_type == ModType::Unknown {
        ModType::Mod
    } else {
        mod_type
    };
    let url = if installed.slug.is_empty() || !installed.source.is_provider() {
        String::new()
    } else {
        get_mod_url(installed.slug.clone(), mod_type, installed.source.clone())
    };
    Mod {
        name: if installed.name.is_empty() {
            installed.id.clone()
        } else {
            installed.name.clone()
        },
        id: installed.id.clone(),
        download_count: installed.download_count,
        version: installed.version.clone(),
        date_modified: String::new(),
        mod_type,
        source: installed.source.clone(),
        slug: installed.slug.clone(),
        thumbnail_urls: installed.thumbnail_urls.clone(),
        url,
        description: installed.description.clone(),
        license: installed.license.clone(),
        mod_icon_url: installed.mod_icon_url.clone(),
        downloadable: false,
        show_previous_version: false,
        new_version: None,
        deleteable: true,
        autoinstallable: false,
        selectable: false,
        modpack: Some(modpack.to_string()),
        select_url: None,
    }
}

/// Whether the header offers to upload `modpack`'s unknown jars: to an
/// account that may upload, while there are some, and while the panel is
/// open, so it stays closable once the last one is uploaded.
pub fn offers_uploads(modpack: &LocalModpack, account: Option<&AccountInfo>, open: bool) -> bool {
    open || (modpack.unknown_mods && account.is_some_and(|account| account.can_upload_mods))
}

/// Whether the pages may offer to update, identify, share or sync `modpack`.
/// The host refuses all of them for a pack whose `modConfigV2.json` doesn't
/// parse; applying, exporting and deleting it still work.
pub fn changeable(modpack: &LocalModpack) -> bool {
    modpack.manifest_error.is_none()
}

/// Why a pack whose `modConfigV2.json` doesn't parse can't be changed or
/// synced, as the desktop app's broken-pack notice says it.
pub fn unreadable_notice(modpack: &LocalModpack) -> Option<impl IntoElement + use<>> {
    let error = modpack.manifest_error.as_deref()?;
    Some(widgets::warning_box(t_with(
        "modpackUnreadable",
        &[("error", error)],
    )))
}

/// Splits a user search query into lowercase whitespace-separated tokens.
pub fn tokenize_mod_query(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Whether every search token matches at least one searchable field of `item`
/// (name, slug, description, or id). Deliberately skips `source` so queries
/// like "mod" or "forge" don't match every Modrinth or CurseForge mod.
/// An uploaded mod's id is its file's hash, which no one searches for.
pub fn matches_mod_search(item: &Mod, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let id = if item.source == ModSource::Quadrant {
        String::new()
    } else {
        item.id.to_lowercase()
    };
    let fields = [
        item.name.to_lowercase(),
        item.slug.to_lowercase(),
        item.description.to_lowercase(),
        id,
    ];
    tokens
        .iter()
        .all(|token| fields.iter().any(|field| field.contains(token.as_str())))
}

/// Whether an unknown file group matches every token via its file name or any
/// of its proposed mods.
pub fn matches_unknown_search(unknown: &Unknown, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let file_name = unknown.file_name.to_lowercase();
    tokens.iter().all(|token| {
        file_name.contains(token.as_str())
            || unknown
                .proposals
                .iter()
                .any(|proposal| matches_mod_search(proposal, std::slice::from_ref(token)))
    })
}

/// The indices into `cards` matching `query`, in their original order.
pub fn filtered_indices(cards: &[Rc<Mod>], query: &str) -> Vec<usize> {
    let tokens = tokenize_mod_query(query);
    if tokens.is_empty() {
        return (0..cards.len()).collect();
    }
    cards
        .iter()
        .enumerate()
        .filter(|(_, card)| matches_mod_search(card, &tokens))
        .map(|(index, _)| index)
        .collect()
}

/// The search bar shared by local modpacks (`ModpackView`) and shared/cloud
/// modpacks (`SharedPack`), after the desktop app's `ModpackSearchBar`.
pub fn mod_search_bar(
    search: &Entity<InputState>,
    query: &str,
    match_count: Option<(usize, usize)>,
) -> impl IntoElement {
    let has_text = !query.is_empty();
    let has_query = !query.trim().is_empty();
    let clear_search = search.clone();
    let input = Input::new(search)
        .appearance(false)
        .aria_label(t("searchModsInModpack"))
        .prefix(
            Icon::new(MdIcon::Search)
                .size_4()
                .text_color(theme::palette().text_muted),
        )
        .when(has_text, |this| {
            this.suffix(
                div()
                    .id("clear-mod-search-icon")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_7()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(theme::palette().text_muted)
                    .hover(|this| {
                        this.bg(theme::palette().control_hover)
                            .text_color(theme::palette().text_bright)
                    })
                    .tooltip(|window, cx| Tooltip::new(t("clearSearch")).build(window, cx))
                    .child(Icon::new(MdIcon::Close).size_4())
                    .on_click(move |_, window, cx| {
                        clear_search.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                            input.focus(window, cx);
                        });
                    }),
            )
        })
        .h_10()
        .pl_3p5()
        .pr_3()
        .rounded_full()
        .bg(theme::palette().control)
        .text_sm()
        .font_weight(FontWeight::BOLD);

    h_flex()
        .w_full()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w_0().child(input))
        .when(has_query, |this| {
            this.when_some(match_count, |this, (shown, total)| {
                this.child(
                    div()
                        .flex_none()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::palette().text_muted)
                        .child(t_with(
                            "modSearchCount",
                            &[("shown", &shown.to_string()), ("total", &total.to_string())],
                        )),
                )
            })
        })
}

/// Empty state when a mod search matches nothing, with a button to clear it.
pub fn empty_mod_search(query: &str, search: Option<Entity<InputState>>, cx: &App) -> AnyElement {
    let trimmed = query.trim();
    v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .px_5()
        .py_12()
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
        .text_color(theme::palette().text_muted)
        .child(
            Icon::new(MdIcon::Search)
                .size_12()
                .text_color(theme::palette().text_disabled),
        )
        .child(
            div()
                .mt_4()
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(theme::palette().text_soft)
                .child(t_with("noMatchingMods", &[("query", trimmed)])),
        )
        .when_some(search, |this, search| {
            this.child(
                widgets::pill_button(
                    "clear-mod-search",
                    Tone::Control,
                    t("clearSearch"),
                    None,
                    cx,
                )
                .mt_4()
                .on_click(move |_, window, cx| {
                    search.update(cx, |input, cx| {
                        input.set_value(String::new(), window, cx);
                        input.focus(window, cx);
                    });
                }),
            )
        })
        .into_any_element()
}

/// The modpack's mods as cards, most downloaded first.
pub fn installed_cards(modpack: &LocalModpack) -> Vec<Mod> {
    let mut cards: Vec<Mod> = modpack
        .mods
        .iter()
        .map(|installed| installed_card(installed, &modpack.name))
        .collect();
    cards.sort_by_key(|card| std::cmp::Reverse(card.download_count));
    cards
}

/// `card` with its provider's record, when there is one: the provider's
/// title, icon, downloads and description, and the card's own actions.
pub fn with_record(card: &Mod, record: Option<&Mod>) -> Mod {
    match record {
        Some(record) => Mod {
            id: card.id.clone(),
            downloadable: card.downloadable,
            show_previous_version: card.show_previous_version,
            new_version: card.new_version.clone(),
            deleteable: card.deleteable,
            autoinstallable: card.autoinstallable,
            selectable: card.selectable,
            modpack: card.modpack.clone(),
            select_url: card.select_url.clone(),
            ..record.clone()
        },
        None => card.clone(),
    }
}

/// The keys the catalog knows `cards` by.
pub fn catalog_keys(cards: &[Mod]) -> Vec<ModKey> {
    cards
        .iter()
        .filter_map(|card| ModKey::new(&card.source, &card.id))
        .collect()
}

/// "Alpha | Fabric | 1.21.1 | 3 Mod(s)", plus the sync date once there is
/// one.
pub fn summary(modpack: &LocalModpack, count: usize) -> String {
    let mut line = format!(
        "{} | {} | {} | {}",
        modpack.name,
        modpack.mod_loader,
        modpack.version,
        t_with("modCount", &[("amount", &count.to_string())])
    );
    if modpack.last_synced > 0
        && let Some(date) = Local.timestamp_millis_opt(modpack.last_synced).single()
    {
        let date = date.format("%a, %D, %H:%M").to_string();
        line.push_str(" | ");
        line.push_str(&t_with("localSyncDate", &[("date", &date)]));
    }
    line
}

/// The header's bar: the way back, then the summary and the pack's actions
/// centred in what is left.
fn header_bar(
    back: Option<Button>,
    summary: String,
    actions: impl IntoIterator<Item = Button>,
) -> Div {
    header_row(back, summary.into(), actions)
        .mt_2()
        .mb_5()
        .p_4()
        .rounded(theme::radius_card())
        .bg(theme::palette().control)
}

/// What a header's bar holds: a way back, then the summary and the actions.
pub fn header_row(
    back: Option<Button>,
    summary: SharedString,
    actions: impl IntoIterator<Item = Button>,
) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .font_weight(FontWeight::BOLD)
        .children(back)
        .child(
            // A flex item is as wide as its content unless it may be
            // narrower. In a bar too narrow for one line the buttons, which
            // never shrink, move below the summary, and a summary longer
            // than the bar wraps.
            h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .justify_center()
                .items_center()
                .gap_x_4()
                .gap_y_2()
                .child(div().min_w_0().text_center().child(summary))
                .children(actions),
        )
}

/// Asks about [`CONCURRENCY`] mods at a time, in the cards' order.
async fn check_updates(
    host: QuadrantHost,
    modpack: LocalModpack,
    cards: Vec<Mod>,
) -> anyhow::Result<Vec<Mod>> {
    let checks: Vec<_> = stream::iter(cards)
        .map(|card| {
            host.check_mod_updates(
                card,
                modpack.version.clone(),
                modpack.mod_loader,
                modpack.name.clone(),
            )
        })
        .buffered(CONCURRENCY)
        .collect()
        .await;
    let mut updates = Vec::new();
    for check in checks {
        match check {
            Ok(Some(update)) => updates.push(update),
            Ok(None) => {}
            Err(error) => log::warn!("update check failed: {error:#}"),
        }
    }
    updates.sort_by_key(|update| std::cmp::Reverse(update.download_count));
    Ok(updates)
}

/// Looks each found file up, [`CONCURRENCY`] at a time, and groups the
/// proposals by file in the order they were found.
async fn identify(host: QuadrantHost, modpack: LocalModpack) -> anyhow::Result<Vec<Unknown>> {
    let found = host.identify_modpack(modpack.name.clone()).await?;
    let lookups: Vec<_> = stream::iter(found)
        .map(|found| {
            let host = host.clone();
            let modpack = &modpack;
            async move {
                let installed = &found.installed_mod;
                let args = GetModArgs {
                    id: installed.id.clone(),
                    downloadable: false,
                    show_previous_version: false,
                    deletable: false,
                    version_target: String::new(),
                    mod_loader: modpack.mod_loader,
                    modpack: modpack.name.clone(),
                    selectable: true,
                    select_url: Some(installed.download_url.clone()),
                };
                let proposal = match installed.source {
                    ModSource::Modrinth => host.get_mod_modrinth(args).await.ok(),
                    #[cfg(feature = "curseforge")]
                    ModSource::CurseForge => host.get_mod_curseforge(args).await.ok(),
                    _ => None,
                };
                (found.file_name, proposal)
            }
        })
        .buffered(CONCURRENCY)
        .collect()
        .await;
    let mut unknowns: Vec<Unknown> = Vec::new();
    for (file_name, proposal) in lookups {
        let Some(proposal) = proposal else {
            continue;
        };
        match unknowns
            .iter_mut()
            .find(|unknown| unknown.file_name == file_name)
        {
            Some(unknown) => unknown.proposals.push(proposal),
            None => unknowns.push(Unknown {
                file_name,
                proposals: vec![proposal],
            }),
        }
    }
    Ok(unknowns)
}

/// What a [`ModpackView`] tells the page it sits in.
pub enum ModpackViewEvent {
    /// The back button was pressed.
    Back,
    /// A change to the modpack finished; its manifest should be re-read.
    Changed,
}

pub struct ModpackView {
    modpack: LocalModpack,
    /// Shows a way back, for a Details view.
    back: bool,
    /// The manifest's mods as cards, most downloaded first.
    cards: Vec<Mod>,
    mode: Mode,
    updates: Loadable<Vec<Mod>>,
    unknowns: Loadable<Vec<Unknown>>,
    running: Vec<Op>,
    /// Download progress of running updates, by mod id.
    progress: HashMap<String, i32>,
    /// Updates installed from here, whose cards go away.
    finished: Vec<String>,
    /// The newest update check or identification; replacing it drops a
    /// stale answer.
    checking: Task<()>,
    list: GridList,
    /// The grid's row heights, so an unchanged row lays out once.
    row_heights: RowHeights,
    /// The cards the grid shows this frame, as indices into the mode's
    /// cards.
    shown: Vec<usize>,
    /// The mode's cards as their providers know them, made again once the
    /// catalog or the cards change rather than for every card drawn.
    merged: Option<(Mode, Vec<Rc<Mod>>)>,
    /// The cards' `Mod.tsx` entrance, and where it puts them this frame.
    entrance: CardEntrance,
    card_frame: Option<(Pixels, f32)>,
    /// Filter input for searching mods in this pack; created on first render
    /// since `InputState` needs a `Window`.
    search: Option<Entity<InputState>>,
    /// Set when `set_modpack` receives a different pack name so the input
    /// clears on the next render.
    clear_search: bool,
    _search_changed: Option<Subscription>,
    _prefs_changed: Option<Subscription>,
    catalog: Entity<ModCatalog>,
    _catalog_changed: Subscription,
    /// Who is signed in, which decides whether uploads are offered.
    session: Entity<Session>,
    _session_changed: Subscription,
    /// The upload panel, kept once opened so uploads it runs report back.
    uploads: Option<(Entity<UnknownModUploads>, Subscription)>,
    _progress: Task<()>,
}

impl EventEmitter<ModpackViewEvent> for ModpackView {}

impl ModpackView {
    pub fn new(modpack: LocalModpack, back: bool, cx: &mut Context<Self>) -> Self {
        let catalog = ModCatalog::global(cx);
        let catalog_changed = cx.observe(&catalog, |this: &mut Self, _, cx| {
            this.merged = None;
            cx.notify();
        });
        let progress = watch_mod_progress(cx, |this: &mut Self, progress, cx| {
            if progress.stage == ModStage::Download
                && this.running.iter().any(|op| op.id() == progress.mod_id)
            {
                this.progress.insert(progress.mod_id, progress.percent);
                cx.notify();
            }
        });
        let session = Session::global(cx);
        let session_changed = cx.observe(&session, |_, _, cx| cx.notify());
        let cards = installed_cards(&modpack);
        let keys = catalog_keys(&cards);
        catalog.update(cx, |catalog, cx| catalog.want(keys, cx));
        Self {
            modpack,
            back,
            cards,
            mode: Mode::Mods,
            updates: Loadable::Idle,
            unknowns: Loadable::Idle,
            running: Vec::new(),
            progress: HashMap::new(),
            finished: Vec::new(),
            checking: Task::ready(()),
            list: GridList::new(ROW_HINT),
            row_heights: RowHeights::default(),
            shown: Vec::new(),
            merged: None,
            entrance: CardEntrance::Pending,
            card_frame: None,
            search: None,
            clear_search: false,
            _search_changed: None,
            _prefs_changed: None,
            catalog,
            _catalog_changed: catalog_changed,
            session,
            _session_changed: session_changed,
            uploads: None,
            _progress: progress,
        }
    }

    /// Creates the search input once a `Window` is available, subscribing to
    /// changes and language switches.
    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let search = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t("searchModsInModpack"))
                    .clean_on_escape()
            });
            let changed = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            let prefs = cx.observe_global_in::<Prefs>(window, |this, window, cx| {
                if let Some(search) = &this.search {
                    search.update(cx, |input, cx| {
                        input.set_placeholder(t("searchModsInModpack"), window, cx);
                    });
                }
            });
            self.search = Some(search);
            self._search_changed = Some(changed);
            self._prefs_changed = Some(prefs);
        }
        if self.clear_search {
            self.clear_search = false;
            if let Some(search) = &self.search {
                search.update(cx, |input, cx| input.set_value(String::new(), window, cx));
            }
        }
    }

    /// Focuses the mod search box when the pack has mods to search.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Uploads || (self.cards.is_empty() && self.mode != Mode::Identify) {
            return;
        }
        self.ensure_search(window, cx);
        if let Some(search) = &self.search {
            search.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn query(&self, cx: &App) -> SharedString {
        self.search
            .as_ref()
            .map(|search| search.read(cx).value())
            .unwrap_or_default()
    }

    pub fn modpack(&self) -> &LocalModpack {
        &self.modpack
    }

    /// Scrolls the mods down by `distance`, for screenshots.
    #[cfg(feature = "screenshot")]
    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.list.state().scroll_by(distance);
        cx.notify();
    }

    /// Plays the cards' entrance again, as the desktop app's cards mount
    /// again each time their page is shown.
    pub fn replay_entrance(&mut self, cx: &mut Context<Self>) {
        self.entrance.restart();
        cx.notify();
    }

    /// Shows the re-read manifest of the same modpack.
    pub fn set_modpack(&mut self, modpack: LocalModpack, cx: &mut Context<Self>) {
        if self.modpack.name != modpack.name {
            self.clear_search = true;
            self.uploads = None;
            if self.mode == Mode::Uploads {
                self.mode = Mode::Mods;
            }
        }
        self.cards = installed_cards(&modpack);
        self.merged = None;
        self.modpack = modpack;
        let keys = catalog_keys(&self.cards);
        self.catalog
            .update(cx, |catalog, cx| catalog.want(keys, cx));
        cx.notify();
    }

    /// Goes back to the list and drops the check of the mode it leaves.
    fn show_mods(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Mods;
        self.checking = Task::ready(());
        self.entrance.restart();
        cx.notify();
    }

    /// The Update button: checks every mod, or goes back to the list.
    pub fn toggle_updates(&mut self, cx: &mut Context<Self>) {
        self.close_uploads(cx);
        if self.mode == Mode::Updates {
            self.show_mods(cx);
            return;
        }
        self.mode = Mode::Updates;
        self.updates = Loadable::Loading;
        self.finished.clear();
        let catalog = self.catalog.read(cx);
        // An uploaded file has no newer versions to look for.
        let cards: Vec<Mod> = self
            .cards
            .iter()
            .filter(|card| card.source != ModSource::Quadrant)
            .map(|card| with_record(card, catalog.get(&card.source, &card.id)))
            .collect();
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, move |host| check_updates(host, modpack, cards));
        self.checking = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if matches!(&result, Ok(updates) if updates.is_empty()) {
                    this.mode = Mode::Mods;
                    snackbar::show(cx, SnackbarKind::Neutral, t("allModsUpToDate"));
                }
                this.updates = Loadable::from_result(result);
                this.merged = None;
                this.entrance.restart();
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn toggle_identify(&mut self, cx: &mut Context<Self>) {
        self.close_uploads(cx);
        if self.mode == Mode::Identify {
            self.show_mods(cx);
            return;
        }
        self.mode = Mode::Identify;
        self.unknowns = Loadable::Loading;
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, move |host| identify(host, modpack));
        self.checking = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if matches!(&result, Ok(unknowns) if unknowns.is_empty()) {
                    this.mode = Mode::Mods;
                }
                this.unknowns = Loadable::from_result(result);
                this.entrance.restart();
                cx.notify();
            });
        });
        cx.notify();
    }

    /// The upload button: opens the panel, or goes back to the list.
    pub fn toggle_uploads(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Uploads {
            self.close_uploads(cx);
            return;
        }
        self.mode = Mode::Uploads;
        // An update check or identification still running would switch the
        // view back to the list when it lands.
        self.checking = Task::ready(());
        match &self.uploads {
            Some((panel, _)) => panel.update(cx, |panel, cx| panel.reopen(cx)),
            None => {
                let name = self.modpack.name.clone();
                let panel = cx.new(|cx| UnknownModUploads::new(name, cx));
                let changed = cx.subscribe(&panel, |_, _, _: &PackChanged, cx| {
                    cx.emit(ModpackViewEvent::Changed);
                });
                self.uploads = Some((panel, changed));
            }
        }
        cx.notify();
    }

    /// Goes back to the list from the upload panel and closes it, as the
    /// desktop app unmounts it. A batch stops after its file in flight.
    pub fn close_uploads(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Uploads {
            return;
        }
        if let Some((panel, _)) = &self.uploads {
            panel.update(cx, |panel, cx| panel.close(cx));
        }
        self.show_mods(cx);
    }

    /// Whether a change is running. The page that closed this view keeps it
    /// alive until the change ends, so its result is still reported.
    pub fn busy(&self, cx: &App) -> bool {
        !self.running.is_empty()
            || self
                .uploads
                .as_ref()
                .is_some_and(|(panel, _)| panel.read(cx).working())
    }

    fn running_on(&self, id: &str) -> bool {
        self.running.iter().any(|op| op.id() == id)
    }

    pub fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        if self.running_on(op.id()) {
            return;
        }
        self.running.push(op.clone());
        let done_text = op.done_text();
        let task = Backend::global(cx).run(cx, {
            let op = op.clone();
            move |host| op.perform(host)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running.retain(|running| running.id() != op.id());
                this.progress.remove(op.id());
                match result {
                    Ok(()) => {
                        this.settle(&op);
                        snackbar::show(cx, SnackbarKind::Success, done_text);
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.emit(ModpackViewEvent::Changed);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Drops what a finished op made stale from the update and identify
    /// lists.
    fn settle(&mut self, op: &Op) {
        match op {
            Op::Update { id, .. } => self.finished.push(id.clone()),
            Op::Register { id, .. } => {
                if let Loadable::Ready(unknowns) = &mut self.unknowns {
                    unknowns.retain(|unknown| {
                        !unknown.proposals.iter().any(|proposal| &proposal.id == id)
                    });
                    if unknowns.is_empty() && self.mode == Mode::Identify {
                        self.mode = Mode::Mods;
                    }
                }
            }
            Op::Delete { .. } => {}
        }
    }

    fn press(&mut self, press: CardPress, item: &Mod, cx: &mut Context<Self>) {
        let modpack = self.modpack.name.clone();
        let op = match press {
            CardPress::Delete => Some(Op::Delete {
                modpack,
                id: item.id.clone(),
            }),
            CardPress::Primary(Primary::Update) => Op::update(&modpack, item),
            CardPress::Select => Some(Op::Register {
                modpack,
                id: item.id.clone(),
                source: item.source.clone(),
                download_url: item.select_url.clone().unwrap_or_default(),
            }),
            CardPress::Primary(Primary::Download | Primary::Installed) | CardPress::Open => None,
        };
        if let Some(op) = op {
            self.run(op, cx);
        }
    }

    /// The cards of the current mode the grid lays out.
    fn grid_cards(&self) -> Option<&[Mod]> {
        match (self.mode, &self.updates) {
            (Mode::Mods, _) if !self.cards.is_empty() => Some(&self.cards),
            (Mode::Updates, Loadable::Ready(updates)) => Some(updates),
            _ => None,
        }
    }

    /// `item` as its provider knows it, and how its card is drawn.
    fn shown(&self, item: &Mod, cx: &App) -> (Rc<Mod>, CardStatus) {
        let item = with_record(item, self.catalog.read(cx).get(&item.source, &item.id));
        let status = self.status(&item.id);
        (Rc::new(item), status)
    }

    fn status(&self, id: &str) -> CardStatus {
        CardStatus {
            progress: self
                .running_on(id)
                .then(|| self.progress.get(id).copied().unwrap_or(0)),
            ..CardStatus::default()
        }
    }

    /// Makes [`Self::merged`] for the current mode, unless it is.
    fn merge(&mut self, cx: &App) {
        if self
            .merged
            .as_ref()
            .is_some_and(|(mode, _)| *mode == self.mode)
        {
            return;
        }
        let catalog = self.catalog.read(cx);
        let merged = self
            .grid_cards()
            .unwrap_or_default()
            .iter()
            .map(|card| Rc::new(with_record(card, catalog.get(&card.source, &card.id))))
            .collect();
        self.merged = Some((self.mode, merged));
    }

    fn card(
        &self,
        index: usize,
        (item, status): &(Rc<Mod>, CardStatus),
        slot: Option<CardSlot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_press: OnCardPress<Self> =
            Rc::new(|this, press, item, _, _, cx| this.press(press, item, cx));
        motion::card_at(
            mod_card(index, item, *status, slot, on_press, cx),
            self.card_frame,
        )
        .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match (self.mode, &self.updates) {
            (Mode::Updates, Loadable::Ready(updates)) => {
                updates.iter().filter(|update| update.downloadable).count()
            }
            _ => self.modpack.mods.len(),
        };
        let readable = changeable(&self.modpack);
        let uploads = offers_uploads(
            &self.modpack,
            self.session.read(cx).signed_in(),
            self.mode == Mode::Uploads,
        );
        let back = self.back.then(|| {
            widgets::cancel_button("back", t("cancel"), cx)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(ModpackViewEvent::Back)))
        });
        let update = readable.then(|| {
            widgets::pill_button(
                "updates",
                Tone::Primary,
                t("update"),
                Some(MdIcon::Update),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_updates(cx)))
        });
        let identify = (readable && self.modpack.unknown_mods).then(|| {
            widgets::pill_button(
                "identify",
                Tone::Inset,
                t("identifyUnknownMods"),
                Some(MdIcon::PermIdentity),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_identify(cx)))
        });
        let upload = (readable && uploads).then(|| {
            widgets::pill_button(
                "upload-unknown",
                Tone::Inset,
                t("uploadUnknownMods"),
                Some(MdIcon::CloudUpload),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_uploads(cx)))
        });
        let header = header_bar(
            back,
            summary(&self.modpack, count),
            update.into_iter().chain(identify).chain(upload),
        );
        let query = self.query(cx);
        let match_count = self.match_count(&query);
        let show_search = match self.mode {
            Mode::Identify => true,
            Mode::Uploads => false,
            Mode::Mods | Mode::Updates => !self.cards.is_empty(),
        };
        v_flex()
            .w_full()
            .child(header)
            .children(unreadable_notice(&self.modpack).map(|notice| div().mb_5().child(notice)))
            .when(show_search, |this| {
                this.when_some(self.search.as_ref(), |this, search| {
                    this.child(div().mb_4().ml_2().mr_4().child(mod_search_bar(
                        search,
                        &query,
                        match_count,
                    )))
                })
            })
    }

    /// `(shown, total)` for the active mode once its list has loaded.
    fn match_count(&self, query: &str) -> Option<(usize, usize)> {
        match self.mode {
            Mode::Mods => {
                let total = self.cards.len();
                (total > 0).then_some((self.shown.len(), total))
            }
            Mode::Updates => match &self.updates {
                Loadable::Ready(updates) => {
                    let total = unfinished(updates, Mode::Updates, &self.finished).len();
                    (total > 0).then_some((self.shown.len(), total))
                }
                _ => None,
            },
            Mode::Identify => match &self.unknowns {
                Loadable::Ready(unknowns) if !unknowns.is_empty() => {
                    let tokens = tokenize_mod_query(query);
                    let shown = unknowns
                        .iter()
                        .filter(|unknown| matches_unknown_search(unknown, &tokens))
                        .count();
                    Some((shown, unknowns.len()))
                }
                _ => None,
            },
            Mode::Uploads => None,
        }
    }

    /// The body when it isn't a grid: a waiting panel, an empty search state,
    /// or the identification.
    fn render_single(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query(cx);
        let searching = !query.trim().is_empty();
        match self.mode {
            Mode::Mods => {
                if !self.cards.is_empty() && searching {
                    div()
                        .ml_2()
                        .mr_4()
                        .mb_12()
                        .child(empty_mod_search(&query, self.search.clone(), cx))
                        .into_any_element()
                } else {
                    waiting("-".into_any_element())
                }
            }
            Mode::Updates => match &self.updates {
                Loadable::Ready(updates)
                    if searching
                        && !unfinished(updates, Mode::Updates, &self.finished).is_empty() =>
                {
                    div()
                        .ml_2()
                        .mr_4()
                        .mb_12()
                        .child(empty_mod_search(&query, self.search.clone(), cx))
                        .into_any_element()
                }
                Loadable::Failed(error) => waiting(error.clone().into_any_element()),
                _ => waiting(spinner()),
            },
            Mode::Identify => match &self.unknowns {
                Loadable::Ready(unknowns) => {
                    let tokens = tokenize_mod_query(&query);
                    let matched: Vec<&Unknown> = unknowns
                        .iter()
                        .filter(|unknown| matches_unknown_search(unknown, &tokens))
                        .collect();
                    if matched.is_empty() && searching && !unknowns.is_empty() {
                        return div()
                            .ml_2()
                            .mr_4()
                            .mb_12()
                            .child(empty_mod_search(&query, self.search.clone(), cx))
                            .into_any_element();
                    }
                    let columns = mod_grid::modpack_columns(window.viewport_size().width) as u16;
                    let mut offset = 0;
                    let groups: Vec<AnyElement> = matched
                        .into_iter()
                        .map(|unknown| {
                            let cards: Vec<AnyElement> = unknown
                                .proposals
                                .iter()
                                .enumerate()
                                .map(|(index, item)| {
                                    self.card(offset + index, &self.shown(item, cx), None, cx)
                                })
                                .collect();
                            offset += unknown.proposals.len();
                            v_flex()
                                .my_2()
                                .p_4()
                                .rounded(theme::radius_card())
                                .bg(theme::palette().surface)
                                .child(
                                    div()
                                        .min_w_0()
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!("{} ->", unknown.file_name)),
                                )
                                .child(
                                    div()
                                        .mt_8()
                                        .w_full()
                                        .grid()
                                        .grid_cols(columns)
                                        .gap_4()
                                        .children(cards),
                                )
                                .into_any_element()
                        })
                        .collect();
                    v_flex().children(groups).into_any_element()
                }
                Loadable::Failed(error) => waiting(error.clone().into_any_element()),
                Loadable::Idle | Loadable::Loading => waiting(spinner()),
            },
            Mode::Uploads => match &self.uploads {
                Some((panel, _)) => div()
                    .ml_2()
                    .mr_4()
                    .mb_12()
                    .child(panel.clone())
                    .into_any_element(),
                None => waiting(spinner()),
            },
        }
    }

    fn render_item(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shape = self.list.shape();
        match shape.item(ix) {
            Item::Header(_) => v_flex()
                .w_full()
                .px_4()
                .pt_4()
                .child(self.render_header(cx))
                .into_any_element(),
            Item::Row { row, cards } => {
                let gap = if self.mode == Mode::Updates {
                    rems(1.5)
                } else {
                    rems(1.)
                };
                let merged = self.merged.as_ref().map_or(&[][..], |(_, merged)| merged);
                let shown: Vec<(Rc<Mod>, CardStatus)> = self.shown[cards.clone()]
                    .iter()
                    .filter_map(|&card| merged.get(card))
                    .map(|card| (card.clone(), self.status(&card.id)))
                    .collect();
                let key = self.row_heights.key(
                    shape.rows.columns,
                    shown.iter().map(|(item, status)| card_key(item, *status)),
                    u64::from(self.mode == Mode::Updates),
                );
                let elements: Vec<AnyElement> = shown
                    .iter()
                    .zip(cards)
                    .enumerate()
                    .map(|(column, (card, index))| {
                        let slot = CardSlot {
                            heights: &self.row_heights,
                            row: key,
                            first: column == 0,
                        };
                        self.card(index, card, Some(slot), cx)
                    })
                    .collect();
                grid_row(
                    row,
                    shape.rows.len(),
                    gap,
                    mod_grid::row(shape.rows.columns, gap, elements),
                )
            }
            Item::Trailer(_) => v_flex()
                .w_full()
                .px_4()
                .pb_4()
                .child(self.render_single(window, cx))
                .into_any_element(),
        }
    }
}

/// The indices of the merged cards to draw: skipping updates already installed
/// and mods that don't match `query`.
fn shown_cards(cards: &[Rc<Mod>], mode: Mode, finished: &[String], query: &str) -> Vec<usize> {
    let tokens = tokenize_mod_query(query);
    cards
        .iter()
        .enumerate()
        .filter(|(_, card)| mode != Mode::Updates || !finished.contains(&card.id))
        .filter(|(_, card)| matches_mod_search(card, &tokens))
        .map(|(index, _)| index)
        .collect()
}

/// The indices of the cards to draw. Updated mods leave the update list,
/// which is a stale check result; in the installed list they stay.
fn unfinished(cards: &[Mod], mode: Mode, finished: &[String]) -> Vec<usize> {
    cards
        .iter()
        .enumerate()
        .filter(|(_, card)| mode != Mode::Updates || !finished.contains(&card.id))
        .map(|(index, _)| index)
        .collect()
}

/// Row `row` of `rows` of a virtualized grid of cards: a slice of the
/// slate-800 panel the grid sits on, `gap` below it until the last.
pub fn grid_row(row: usize, rows: usize, gap: gpui::Rems, cards: gpui::Div) -> AnyElement {
    let first = row == 0;
    let last = row + 1 == rows;
    v_flex()
        .w_full()
        .px_4()
        .when(last, |this| this.pb_4())
        .child(
            div()
                .ml_2()
                .mr_4()
                .when(last, |this| this.mb_12())
                .px_4()
                .bg(theme::palette().surface)
                .map(|this| if last { this.pb_4() } else { this.pb(gap) })
                .when(first, |this| this.pt_4().rounded_t(theme::radius_card()))
                .when(last, |this| this.rounded_b(theme::radius_card()))
                .child(cards),
        )
        .into_any_element()
}

fn spinner() -> AnyElement {
    widgets::circular_progress("progress").into_any_element()
}

impl Render for ModpackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_search(window, cx);
        let width = window.viewport_size().width;
        self.row_heights.next_frame(width);
        self.card_frame = self.entrance.frame(window);
        self.merge(cx);
        let query = self.query(cx);
        let (rows, shown, trailers) = match self.grid_cards() {
            Some(cards) => {
                let columns = match self.mode {
                    Mode::Updates => mod_grid::update_columns(width),
                    Mode::Mods | Mode::Identify | Mode::Uploads => mod_grid::modpack_columns(width),
                };
                let total = unfinished(cards, self.mode, &self.finished).len();
                let merged = self.merged.as_ref().map_or(&[][..], |(_, merged)| merged);
                let shown = shown_cards(merged, self.mode, &self.finished, &query);
                let empty_search = shown.is_empty() && !query.trim().is_empty() && total > 0;
                (
                    Rows::new(shown.len(), columns),
                    shown,
                    usize::from(empty_search),
                )
            }
            None => (Rows::default(), Vec::new(), 1),
        };
        self.shown = shown;
        let shape = Shape {
            headers: 1,
            rows,
            trailers,
        };
        self.list.set_shape(shape);
        div()
            .size_full()
            .relative()
            .child(
                list(
                    self.list.state().clone(),
                    cx.processor(|this, ix, window, cx| this.render_item(ix, window, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(self.list.state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str) -> Mod {
        let installed = InstalledMod::minimal(
            id.into(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/{id}.jar"),
        );
        installed_card(&installed, "pack")
    }

    #[test]
    fn uploads_are_offered_only_to_an_account_that_may_upload() {
        let mut modpack = crate::pages::search::logic::tests::modpack(
            "Pack",
            "1.21.1",
            quadrant_core::models::ModLoader::Fabric,
        );
        modpack.unknown_mods = true;
        let account = |can_upload_mods| AccountInfo {
            id: "1".into(),
            name: "Alex".into(),
            email: String::new(),
            quadrant_sync_limit: 1,
            quadrant_share_limit: 1,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods,
        };

        // Signed out, or the account couldn't be read.
        assert!(!offers_uploads(&modpack, None, false));
        assert!(!offers_uploads(&modpack, Some(&account(false)), false));
        assert!(offers_uploads(&modpack, Some(&account(true)), false));
        modpack.unknown_mods = false;
        assert!(!offers_uploads(&modpack, Some(&account(true)), false));
        // The open panel stays closable after its last file is uploaded.
        assert!(offers_uploads(&modpack, Some(&account(true)), true));
    }

    #[test]
    fn an_uploaded_file_is_a_card_from_its_manifest_entry_alone() {
        let mut installed = InstalledMod::minimal(
            "abc".into(),
            ModSource::Quadrant,
            "https://api.usequadrant.dev/api/v3/quadrant/uploads/files/abc/Mine.jar".into(),
        );
        installed.name = "Mine.jar".into();
        installed.slug = "mine".into();
        let uploaded = installed_card(&installed, "pack");

        assert_eq!(uploaded.name, "Mine.jar");
        assert_eq!(uploaded.url, "");
        assert!(uploaded.deleteable);
        assert!(catalog_keys(std::slice::from_ref(&uploaded)).is_empty());
        crate::i18n::tests::in_locale(crate::i18n::Locale::English, || {
            assert_eq!(
                crate::pages::mod_ui::source_label(&uploaded.source),
                "Uploaded"
            );
        });
    }

    #[test]
    fn an_updated_mod_leaves_the_update_list_but_stays_installed() {
        let cards = [card("sodium"), card("lithium")];
        let finished = ["sodium".to_string()];
        assert_eq!(unfinished(&cards, Mode::Updates, &finished), [1]);
        assert_eq!(unfinished(&cards, Mode::Mods, &finished), [0, 1]);
    }

    #[gpui::test]
    fn a_check_that_was_left_says_nothing_when_it_ends(cx: &mut gpui::TestAppContext) {
        for toggle in [ModpackView::toggle_identify, ModpackView::toggle_updates] {
            let dir = tempfile::tempdir().unwrap();
            let (view, mut cx) = crate::test_app::open(dir.path(), cx, |_, cx| {
                let modpack = crate::pages::search::logic::tests::modpack(
                    "Alpha",
                    "1.21.1",
                    quadrant_core::models::ModLoader::Fabric,
                );
                ModpackView::new(modpack, false, cx)
            });
            view.update(&mut cx, |view, cx| {
                toggle(view, cx);
                toggle(view, cx);
                view.entrance = CardEntrance::Rest;
            });
            for _ in 0..20 {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);
            view.read_with(&cx, |view, _| {
                assert!(
                    matches!(view.entrance, CardEntrance::Rest),
                    "the mods came in again"
                );
            });
        }
    }

    #[test]
    fn a_pack_with_an_unreadable_manifest_is_shown_as_broken() {
        let mut modpack = crate::pages::search::logic::tests::modpack(
            "Pack",
            "1.21.1",
            quadrant_core::models::ModLoader::Fabric,
        );
        assert!(changeable(&modpack));
        assert!(unreadable_notice(&modpack).is_none());
        modpack.manifest_error = Some("expected value at line 1".into());
        assert!(!changeable(&modpack));
        assert!(unreadable_notice(&modpack).is_some());
    }

    #[test]
    fn mod_search_matches_name_slug_description_and_id_across_tokens() {
        let mut sodium = card("AANobbMI");
        sodium.name = "Sodium".into();
        sodium.slug = "sodium".into();
        sodium.description = "Modern rendering engine for Minecraft".into();

        let mut iris = card("YL57xq9U");
        iris.name = "Iris Shaders".into();
        iris.slug = "iris".into();
        iris.description = "Modern shaders mod compatible with Sodium".into();

        let mut jei = card("238222");
        jei.name = "Just Enough Items".into();
        jei.slug = "jei".into();
        jei.description = "View Items and Recipes".into();
        jei.source = ModSource::CurseForge;

        let merged: Vec<Rc<Mod>> = [sodium, iris, jei].into_iter().map(Rc::new).collect();

        assert_eq!(filtered_indices(&merged, ""), [0, 1, 2]);
        assert_eq!(filtered_indices(&merged, "   "), [0, 1, 2]);
        assert_eq!(filtered_indices(&merged, "JEI"), [2]);
        assert_eq!(filtered_indices(&merged, "recipes"), [2]);
        assert_eq!(filtered_indices(&merged, "aanobbmi"), [0]);
        assert_eq!(filtered_indices(&merged, "238222"), [2]);
        assert_eq!(filtered_indices(&merged, "sodium shaders"), [1]);
        assert_eq!(filtered_indices(&merged, "just recipes"), [2]);
        assert!(filtered_indices(&merged, "sodium backpacks").is_empty());
        // Source names are not matched, so searching "mod" doesn't match every Modrinth mod.
        assert!(filtered_indices(&merged, "modrinth").is_empty());
        assert!(filtered_indices(&merged, "curseforge").is_empty());
    }

    #[test]
    fn an_uploaded_mod_is_not_found_by_its_hash() {
        let mut uploaded = card(&"ab12".repeat(32));
        uploaded.name = "Custom.jar".into();
        uploaded.source = ModSource::Quadrant;

        assert!(!matches_mod_search(&uploaded, &tokenize_mod_query("ab12")));
        assert!(matches_mod_search(&uploaded, &tokenize_mod_query("custom")));
    }

    #[test]
    fn shown_cards_combines_update_completion_and_search() {
        let mut sodium = card("sodium");
        sodium.name = "Sodium".into();
        let mut iris = card("iris");
        iris.name = "Iris Shaders".into();
        iris.description = "Compatible with Sodium".into();
        let merged: Vec<Rc<Mod>> = [sodium, iris].into_iter().map(Rc::new).collect();
        let finished = ["sodium".to_string()];

        assert_eq!(
            shown_cards(&merged, Mode::Updates, &finished, "sodium"),
            [1]
        );
        assert_eq!(
            shown_cards(&merged, Mode::Mods, &finished, "sodium"),
            [0, 1]
        );
    }

    #[test]
    fn unknown_mod_search_matches_file_name_and_proposals() {
        let mut lithium = card("gvQqBUqZ");
        lithium.name = "Lithium".into();
        lithium.slug = "lithium".into();
        lithium.description = "General-purpose optimization mod".into();

        let unknown = Unknown {
            file_name: "lithium-fabric-0.12.7.jar".into(),
            proposals: vec![lithium],
        };

        assert!(matches_unknown_search(
            &unknown,
            &tokenize_mod_query("0.12.7")
        ));
        assert!(matches_unknown_search(
            &unknown,
            &tokenize_mod_query("optimization")
        ));
        assert!(matches_unknown_search(
            &unknown,
            &tokenize_mod_query("fabric lithium")
        ));
        assert!(!matches_unknown_search(
            &unknown,
            &tokenize_mod_query("sodium")
        ));
    }

    /// The header's bar in a real gpui window, with the actions a pack with
    /// unknown mods has.
    mod header {
        use gpui::{Bounds, Context, Render, TestAppContext, VisualTestContext, size};

        use super::super::*;

        const SUMMARY: &str = "A Modpack With A Long Name | NeoForge | 1.21.1 | 128 Mod(s) \
            | Last synced: Thu, 12/18/26, 09:14";

        /// The labels of the back, update and identify buttons.
        struct Header([&'static str; 3]);

        const ENGLISH: [&str; 3] = ["Cancel", "Update", "Identify unknown mods"];
        /// The longest set a language has.
        const UKRAINIAN: [&str; 3] = ["Відміна", "Оновити", "Визначити невідомі моди"];

        impl Render for Header {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let action = |id: &'static str, label: &'static str, cx: &App| {
                    widgets::pill_button(id, Tone::Neutral, label, None, cx)
                        .debug_selector(|| id.into())
                };
                let [back, update, identify] = self.0;
                // The root fills the window; the bar inside keeps its own height.
                div().child(
                    header_bar(
                        Some(action("back", back, cx)),
                        SUMMARY.into(),
                        [
                            action("update", update, cx),
                            action("identify", identify, cx),
                        ],
                    )
                    .debug_selector(|| "header".into()),
                )
            }
        }

        fn drawn(
            cx: &mut TestAppContext,
            labels: [&'static str; 3],
            width: f32,
        ) -> impl FnMut(&'static str) -> Bounds<Pixels> {
            cx.update(|cx| {
                gpui_component::init(cx);
                theme::install(cx);
            });
            let (_, cx): (_, &mut VisualTestContext) =
                cx.add_window_view(move |_, _| Header(labels));
            cx.simulate_resize(size(px(width), px(300.)));
            cx.run_until_parked();
            move |selector| cx.debug_bounds(selector).expect(selector)
        }

        /// 640px is narrower than the bar gets in the smallest window.
        #[gpui::test]
        fn the_actions_stay_inside_a_narrow_header(cx: &mut TestAppContext) {
            let mut bounds = drawn(cx, UKRAINIAN, 640.);
            let header = bounds("header");
            assert!(header.right() <= px(640.), "{header:?}");
            let [back, update, identify] = ["back", "update", "identify"].map(&mut bounds);
            for action in [back, update, identify] {
                assert!(
                    header.left() <= action.left() && action.right() <= header.right(),
                    "{action:?} leaves {header:?}"
                );
            }
            // They made room by moving below the summary, side by side.
            assert_eq!(update.top(), identify.top());
            assert!(update.right() <= identify.left());
            assert!(update.top() > back.top());
        }

        #[gpui::test]
        fn a_wide_header_keeps_the_summary_on_one_line(cx: &mut TestAppContext) {
            let mut bounds = drawn(cx, ENGLISH, 2000.);
            assert_eq!(
                bounds("header").size.height,
                bounds("update").size.height + rems(2.).to_pixels(px(16.))
            );
        }
    }
}
