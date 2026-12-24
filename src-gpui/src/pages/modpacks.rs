//! The Apply page: local modpacks, after `ApplyPage` in the desktop app.

use std::{rc::Rc, sync::Arc};

use quadrant_core::{
    account::{
        id::AccountInfo,
        quadrant_sync::{Modpack, SyncedModpack, pair_modpacks},
    },
    events::HostEvent,
    links::parse_share_code,
    models::LocalModpack,
    modpacks::listing_order,
};

use chrono::{DateTime, Local, Utc};
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, div, list, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable as _, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};

use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t, t_with},
    loadable::{Loadable, Reload},
    local_packs::{LocalPacks, Watch},
    mod_catalog::ModCatalog,
    motion,
    ops::{Ended, InFlight, op_button, opener, start},
    pages::{
        mod_grid::HintedList,
        modpack_view::{Back, ModpackView, changeable, unreadable_notice},
    },
    prefs::Prefs,
    session::Session,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Round},
};

mod cloud;
mod details;
mod form;
mod op;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;
mod prism;
mod review;

use cloud::CloudPack;
use form::Editor;
use op::{Op, Outcome};

/// About one modpack card, for the scrollbar until cards are measured.
const CARD_HINT: gpui::Pixels = px(260.);

/// `account`, if it may use Quadrant Sync: signed in, with a sync limit.
fn sync_account(account: Option<&AccountInfo>) -> Option<AccountInfo> {
    account
        .filter(|account| account.quadrant_sync_limit != 0)
        .cloned()
}

/// "Saturday, 09/19/26, 14:11", on this computer's clock.
fn sync_date(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%A, %D, %H:%M").to_string()
}

/// "1.21.1 | Fabric | 3 Mod(s)", plus the local sync date once there is one.
pub fn metadata_line(modpack: &LocalModpack) -> String {
    let mut line = format!(
        "{} | {} | {}",
        modpack.version,
        modpack.mod_loader,
        t_with("modCount", &[("amount", &modpack.mods.len().to_string())])
    );
    if let Some(at) = modpack.synced_at() {
        line.push_str(" | ");
        line.push_str(&t_with("localSyncDate", &[("date", &sync_date(at))]));
    }
    line
}

/// What the page shows: the list, or one modpack's mods.
enum View {
    List,
    /// A local pack's Details.
    Details {
        view: Entity<ModpackView>,
        _events: Subscription,
    },
    /// A Quadrant Share or Quadrant Sync pack, with its download.
    Shared(Box<details::SharedPack>),
}

pub struct ModpacksPage {
    view: View,
    local: Entity<LocalPacks>,
    /// Every modpack as the list orders them, made with `rows`.
    packs: Vec<Modpack<Arc<LocalModpack>, CloudPack>>,
    editor: Entity<Editor>,
    ops: Entity<InFlight<Op>>,
    search: Entity<InputState>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    session: Entity<Session>,
    /// The signed-in account, when it has Quadrant Sync. Without one, every
    /// Sync control is hidden rather than disabled.
    account: Option<AccountInfo>,
    /// `account`'s Quadrant Sync packs; `Idle` without one.
    synced: Loadable<Vec<CloudPack>>,
    /// Why the last listing of the Sync packs failed. The packs an earlier one
    /// found stay in `synced`.
    sync_failed: Option<SharedString>,
    /// The modpacks, the Sync packs, the account or the search changed since
    /// `rows` was made: merging the lists is too slow for every frame.
    rows_stale: bool,
    synced_listing: Reload,
    /// Cards whose Quadrant Sync panel is unfolded, by cloud modpack id.
    open_panels: Vec<String>,
    /// How far the running download is, from the host's progress events.
    install_progress: Option<f64>,
    /// A sync the cloud refused for being older, waiting for the dialog.
    sync_conflict: Option<Arc<LocalModpack>>,
    prism: Entity<prism::PrismMenus>,
    _search_changed: Subscription,
    /// The view the last change of view left, fading out under the new one
    /// until the crossfade ends, and the crossfade's number.
    leaving: Option<(View, usize)>,
    leaving_done: Task<()>,
    /// The open shared pack's read of the account's own uploads.
    trusting: Task<()>,
    /// Counts the installs asked for and the views left since, so a question
    /// whose answer comes too late isn't asked.
    reviewing: usize,
    /// A shared pack's cards' `Mod.tsx` entrance, and where it puts them
    /// this frame.
    shared_entrance: motion::CardEntrance,
    shared_frame: Option<(gpui::Pixels, f32)>,
    _session_changed: Subscription,
    _packs_changed: Subscription,
    /// The list view, virtualized: only the cards on screen are drawn.
    list: HintedList,
    /// What the list's items are, as of the last frame.
    rows: Vec<ListRow>,
}

/// One item of the list view.
#[derive(Clone, Debug, PartialEq)]
enum ListRow {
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

impl ModpacksPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("searchModpacksPlaceholder")));
        let search_changed = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.rows_stale = true;
                cx.notify();
            }
        });
        let session = Session::global(cx);
        let session_changed = cx.observe(&session, |this, _, cx| this.load_synced(cx));
        // A shared pack's cards fill in as their providers answer.
        let catalog = ModCatalog::global(cx);
        cx.observe(&catalog, |this, _, cx| {
            if let View::Shared(shared) = &mut this.view {
                shared.retally(cx);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| match event {
            HostEvent::SyncedModpacksChanged { .. } => this.load_synced(cx),
            HostEvent::ModpackDownloadProgress { modpack, progress } => {
                // Quadrant Sync may be updating another modpack meanwhile.
                if this.is_installing(modpack, cx) {
                    // Only the op's own answer confirms success.
                    this.install_progress = Some(progress.unfinished().fraction());
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();
        // The search field's placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("searchModpacksPlaceholder"), window, cx)
            })
        })
        .detach();
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, Self::op_ended).detach();
        let prism = cx.new(prism::PrismMenus::new);
        let local = LocalPacks::global(cx);
        let packs_changed = cx.observe(&local, |this, _, cx| {
            this.rows_stale = true;
            cx.notify();
        });
        let mut page = Self {
            view: View::List,
            local,
            packs: Vec::new(),
            editor: cx.new(Editor::new),
            ops,
            search,
            watch: Some(LocalPacks::watch(cx)),
            session,
            account: None,
            synced: Loadable::Idle,
            sync_failed: None,
            rows_stale: true,
            synced_listing: Reload::default(),
            open_panels: Vec::new(),
            install_progress: None,
            sync_conflict: None,
            leaving: None,
            leaving_done: Task::ready(()),
            trusting: Task::ready(()),
            reviewing: 0,
            shared_entrance: motion::CardEntrance::Rest,
            shared_frame: None,
            prism,
            _search_changed: search_changed,
            _session_changed: session_changed,
            _packs_changed: packs_changed,
            list: HintedList::new(CARD_HINT),
            rows: Vec::new(),
        };
        page.load_synced(cx);
        page
    }

    /// Reads the account's Quadrant Sync packs, or forgets them once it is
    /// signed out.
    fn load_synced(&mut self, cx: &mut Context<Self>) {
        let account = match self.session.read(cx).account() {
            Loadable::Ready(account) => sync_account(account.as_ref()),
            // The answer to a check comes back here, and until then the
            // packs stay.
            Loadable::Idle | Loadable::Loading => return,
            // Offline, for example, which signs nobody out.
            Loadable::Failed(_) => self.account.clone(),
        };
        self.rows_stale = true;
        cx.notify();
        let id = |account: &Option<AccountInfo>| account.as_ref().map(|account| account.id.clone());
        if id(&account) != id(&self.account) {
            self.synced = Loadable::Idle;
            self.sync_failed = None;
            self.synced_listing = Reload::default();
            self.open_panels.clear();
        }
        self.account = account;
        if self.account.is_none() {
            return;
        }
        self.synced.reload();
        let task = Backend::global(cx).run(cx, |host| async move {
            host.account().get_synced_modpacks(true, None).await
        });
        self.synced_listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show_synced(result);
                if this.synced_listing.landed() {
                    this.load_synced(cx);
                }
                cx.notify();
            });
        }));
    }

    fn show_synced(&mut self, result: anyhow::Result<Vec<SyncedModpack>>) {
        self.rows_stale = true;
        self.sync_failed = None;
        match result {
            Ok(records) => {
                self.synced = Loadable::Ready(records.into_iter().map(CloudPack::from).collect())
            }
            Err(error) => {
                let error = describe(error);
                self.sync_failed = Some(t_with("syncRefreshFailed", &[("error", &error)]));
                if !matches!(self.synced, Loadable::Ready(_)) {
                    self.synced = Loadable::Failed(error);
                }
            }
        }
    }

    /// Reads the modpacks and their Prism Launcher instances again.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.prism.update(cx, |prism, cx| prism.refresh(cx));
        LocalPacks::changed(cx);
    }

    /// Lists the Prism Launcher instances and the Sync packs again as the
    /// page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        self.prism.update(cx, |prism, cx| prism.refresh(cx));
        if self.synced_listing.ask() {
            self.load_synced(cx);
        }
    }

    /// Once the page is hidden the folders needn't be watched for it, and an
    /// open pack's upload panel closes.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        self.reviewing += 1;
        if let View::Details { view, .. } = &self.view {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
    }

    fn is_installing(&self, name: &str, cx: &App) -> bool {
        self.ops
            .read(cx)
            .any(|op| matches!(op, Op::Install { modpack, .. } if modpack.name == name))
    }

    /// Does what only the page can once an op ended, which has said so itself.
    fn op_ended(&mut self, _: Entity<InFlight<Op>>, ended: &Ended<Op>, cx: &mut Context<Self>) {
        if matches!(ended.op, Op::Install { .. }) {
            self.install_progress = None;
        }
        match (&ended.op, &ended.result) {
            (_, Ok(Outcome::Shared { modpack, code })) => {
                let shared = details::SharedPack::from_share((**modpack).clone(), code.clone());
                self.show(View::Shared(Box::new(shared)), cx);
            }
            (Op::Sync { modpack, .. }, Ok(Outcome::OlderThanCloud)) => {
                self.sync_conflict = Some(modpack.clone());
            }
            _ => {}
        }
        self.prism.update(cx, |prism, cx| prism.refresh(cx));
        self.load_synced(cx);
        cx.notify();
    }

    /// Looks a share code up and shows its pack, as a Quadrant Share link
    /// does.
    pub fn import_share(&mut self, code: String, cx: &mut Context<Self>) {
        InFlight::start(Op::ResolveShare(code), cx);
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            let folder = host.get_modpacks_folder()?;
            std::fs::create_dir_all(&folder)?;
            Ok(folder)
        });
        cx.spawn(async move |_, cx| {
            if let Ok(folder) = task.await {
                cx.update(|cx| cx.open_with_system(&folder));
            }
        })
        .detach();
    }

    /// Asks where to save the export, then exports there.
    fn export(&mut self, name: String, cx: &mut Context<Self>) {
        let folder = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&format!("{name}.quadrantExport.zip")));
        cx.spawn(
            async move |_, cx| match super::dialog_choice(chosen.await) {
                Ok(Some(to)) => {
                    cx.update(|cx| InFlight::start(Op::Export { name, to }, cx));
                }
                Ok(None) => {}
                Err(error) => cx.update(|cx| {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                }),
            },
        )
        .detach();
    }

    fn show(&mut self, mut view: View, cx: &mut Context<Self>) {
        self.trusting = Task::ready(());
        self.reviewing += 1;
        if let View::Shared(shared) = &mut view {
            let keys = shared.keys().to_vec();
            ModCatalog::global(cx).update(cx, |catalog, cx| catalog.want(keys, cx));
            shared.retally(cx);
            self.shared_entrance.restart();
            if review::has_uploaded_mods(&shared.modpack.mods) {
                let modpack = shared.modpack.clone();
                let task = Backend::global(cx).run(cx, |host| async move {
                    Ok(host.account().own_upload_hashes().await)
                });
                self.trusting = cx.spawn(async move |this, cx| {
                    let own_uploads = task.await.unwrap_or_default();
                    let _ = this.update(cx, |this, cx| {
                        if let View::Shared(shared) = &mut this.view
                            && Rc::ptr_eq(&shared.modpack, &modpack)
                        {
                            shared.trust_uploads(&own_uploads);
                            cx.notify();
                        }
                    });
                });
            }
        }
        let left = std::mem::replace(&mut self.view, view);
        if let View::Details { view, .. } = &left {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
        if std::mem::discriminant(&left) != std::mem::discriminant(&self.view) {
            let crossfade = self.leaving.as_ref().map_or(0, |(_, id)| id + 1);
            self.leaving = Some((left, crossfade));
            self.leaving_done = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::CROSSFADE).await;
                let _ = this.update(cx, |this, cx| {
                    this.leaving = None;
                    cx.notify();
                });
            });
        }
        cx.notify();
    }

    /// What the title bar names while a pack's mods are open, as the desktop
    /// app titles that content with the pack's name.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        match &self.view {
            View::List => None,
            View::Details { view, .. } => Some(view.read(cx).modpack().name.clone().into()),
            View::Shared(shared) => Some(shared.modpack.name.clone().into()),
        }
    }

    /// Goes back from a pack's mods to the list; false when already there.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.view, View::List) {
            return false;
        }
        self.show(View::List, cx);
        true
    }

    /// Focuses the active view's search box (mod search in Details/Shared, or
    /// modpack search on the list).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.view {
            View::List => self.search.update(cx, |input, cx| input.focus(window, cx)),
            View::Details { view, .. } => {
                view.update(cx, |view, cx| view.focus_search(window, cx));
            }
            View::Shared(shared) => shared.focus_search(window, cx),
        }
    }

    pub fn open_details(&mut self, modpack: Arc<LocalModpack>, cx: &mut Context<Self>) {
        let view = cx.new(|cx| ModpackView::new(modpack, true, cx));
        let events = cx.subscribe(&view, |this, _, _: &Back, cx| this.show(View::List, cx));
        self.show(
            View::Details {
                view,
                _events: events,
            },
            cx,
        );
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .mx_8()
            .my_4()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .flex_basis(gpui::rems(12.))
                    .min_w_0()
                    .child(pill(Input::new(&self.search).appearance(false)).px_4()),
            )
            .child(
                widgets::pill_button("create", Tone::Positive, t("createModpack"), None, cx)
                    .icon(gpui_component::Icon::new(MdIcon::Add).size_5())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.editor
                            .update(cx, |editor, cx| editor.create(window, cx))
                    })),
            )
            .child(opener(
                widgets::round_button("clear", Tone::Control, MdIcon::Clear, Round::Toolbar, cx)
                    .accessibility_label(t("clear"))
                    .tooltip(t("clear")),
                |op| matches!(op, Op::Clear(_)),
                |this: &mut Self, _, cx| this.editor.update(cx, |editor, cx| editor.clear(cx)),
                cx,
            ))
            .child(
                widgets::round_button(
                    "open-folder",
                    Tone::Control,
                    MdIcon::Folder,
                    Round::Toolbar,
                    cx,
                )
                .accessibility_label(t("openModpacksFolder"))
                .tooltip(t("openModpacksFolder"))
                .on_click(cx.listener(|this, _, _, cx| this.open_folder(cx))),
            )
            .child(
                widgets::round_button(
                    "refresh",
                    Tone::Control,
                    MdIcon::Refresh,
                    Round::Toolbar,
                    cx,
                )
                .accessibility_label(t("reload"))
                .tooltip(t("reload"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh(cx);
                    this.load_synced(cx);
                })),
            )
    }

    fn render_card(
        &self,
        index: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let name = SharedString::from(modpack.name.clone());
        let broken = !changeable(modpack);
        let share = widgets::pill_button(
            ("share", index),
            Tone::Primary,
            t("share"),
            Some(MdIcon::Share),
            cx,
        )
        .disabled(broken);
        let share = op_button(share, Op::Share(modpack.name.clone()), start, cx);
        let sync = self.account.is_some().then(|| {
            let button = widgets::pill_button(
                ("sync", index),
                Tone::Positive,
                t("sync"),
                Some(MdIcon::Sync),
                cx,
            )
            .disabled(broken);
            let op = Op::Sync {
                modpack: modpack.clone(),
                overwrite: false,
            };
            op_button(button, op, start, cx)
        });
        let mut line = metadata_line(modpack);
        if let Some(cloud) = cloud {
            line.push_str(" | ");
            line.push_str(&t_with(
                "cloudSyncDate",
                &[("date", &sync_date(cloud.record.synced_at()))],
            ));
        }
        let panel = cloud.and_then(|cloud| self.render_sync_panel(cloud, Some(&modpack.name), cx));
        let apply = if modpack.is_applied {
            widgets::pill_button(
                ("apply", index),
                Tone::Done,
                t("applied"),
                Some(MdIcon::Check),
                cx,
            )
        } else {
            let button = widgets::pill_button(
                ("apply", index),
                Tone::Positive,
                t("apply"),
                Some(MdIcon::Check),
                cx,
            );
            op_button(button, Op::Apply(modpack.name.clone()), start, cx)
        };
        let delete = {
            let button = widgets::pill_button(
                ("delete", index),
                Tone::Destructive,
                t("delete"),
                Some(MdIcon::Delete),
                cx,
            )
            .debug_selector(move || format!("delete-{index}"));
            let title = t_with("confirmDeleteModpack", &[("name", &name)]);
            op_button(
                button,
                Op::Delete(modpack.name.clone()),
                move |_: &mut Self, op: Op, window, cx| {
                    let text = t("confirmDeleteModpackText");
                    op.confirm(title.clone(), text, t("delete"), window, cx)
                },
                cx,
            )
        };
        let update = {
            let button = widgets::pill_button(
                ("update", index),
                Tone::Primary,
                t("update"),
                Some(MdIcon::Edit),
                cx,
            )
            .disabled(broken);
            let modpack = modpack.clone();
            opener(
                button,
                |op| matches!(op, Op::Update { from, .. } if name == *from),
                move |this: &mut Self, window, cx| {
                    let modpack = modpack.clone();
                    this.editor
                        .update(cx, |editor, cx| editor.edit(modpack, window, cx))
                },
                cx,
            )
        };
        let export = {
            let button = widgets::pill_button(
                ("export", index),
                Tone::Neutral,
                t("export"),
                Some(MdIcon::Archive),
                cx,
            );
            let modpack = name.clone();
            opener(
                button,
                |op| matches!(op, Op::Export { name: running, .. } if name == *running),
                move |this: &mut Self, _, cx| this.export(modpack.to_string(), cx),
                cx,
            )
        };
        let details = {
            let modpack = modpack.clone();
            widgets::pill_button(
                ("details", index),
                Tone::Neutral,
                t("details"),
                Some(MdIcon::Info),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_details(modpack.clone(), cx)))
        };
        v_flex()
            .mx_5()
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().page)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .min_w_0()
                            .text_2xl()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(name),
                    )
                    .child(widgets::badge(
                        t("badgeLocal"),
                        Some(MdIcon::Computer),
                        theme::palette().control,
                        theme::palette().text_badge,
                    ))
                    .when(cloud.is_some(), |this| {
                        this.child(widgets::synced_badge(t("badgeSynced")))
                    }),
            )
            .child(div().text_color(theme::palette().text_muted).child(line))
            .children(unreadable_notice(modpack).map(|notice| div().my_2().child(notice)))
            .children(cloud.and_then(cloud::unreadable_notice))
            .children(self.prism.read(cx).applied_line(&modpack.name))
            .child(
                h_flex()
                    .my_2()
                    .flex_wrap()
                    .gap_4()
                    .child(apply)
                    .when(!broken, |this| {
                        this.children(prism::PrismMenus::menu(&self.prism, &modpack.name, cx))
                    })
                    .child(share)
                    .children(sync)
                    .child(update)
                    .child(export)
                    .child(delete)
                    .child(details),
            )
            .children(panel)
    }

    /// Every modpack, each beside its cloud copy, in the list's order. None
    /// before the local ones are read.
    fn all_packs(&self, cx: &App) -> Vec<Modpack<Arc<LocalModpack>, CloudPack>> {
        let local = self.local.read(cx);
        if !matches!(local.packs(), Loadable::Ready(_)) {
            return Vec::new();
        }
        let mut locals: Vec<_> = local.listed().cloned().collect();
        locals.sort_by(|a, b| listing_order(a, b));
        let cloud: &[CloudPack] = match &self.synced {
            Loadable::Ready(synced) => synced,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        };
        pair_modpacks(locals, cloud.iter().cloned())
    }

    /// The list view's items: the toolbar, the share banner, a failed Sync
    /// listing, then the cards, or the one status item in their place.
    fn list_rows(&self, cx: &App) -> Vec<ListRow> {
        let query = self.search.read(cx).value();
        let mut rows = vec![ListRow::Toolbar];
        rows.extend(parse_share_code(&query).map(ListRow::Banner));
        rows.extend(self.sync_failed.clone().map(ListRow::SyncFailed));
        let packs = self.packs.iter().enumerate();
        rows.extend(
            packs
                .filter(|(_, pack)| pack.matches(&query))
                .map(|(place, _)| ListRow::Card(place)),
        );
        if !matches!(rows.last(), Some(ListRow::Card(_))) {
            rows.push(ListRow::Status);
        }
        rows
    }

    /// Points the list at this frame's items, keeping the scroll position,
    /// and hints them again when gpui dropped their heights.
    fn sync_list(&mut self, cx: &App) {
        if !self.rows_stale && !self.list.stale() {
            return;
        }
        let rows = if std::mem::take(&mut self.rows_stale) {
            self.packs = self.all_packs(cx);
            self.list_rows(cx)
        } else {
            self.rows.clone()
        };
        self.list.show(&mut self.rows, rows);
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let first = ix > 0 && !matches!(self.rows[ix - 1], ListRow::Card(_));
        let last = ix + 1 == self.rows.len();
        let panel = |content: AnyElement| {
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
        };
        match row {
            ListRow::Toolbar => div().child(self.render_toolbar(cx)).into_any_element(),
            ListRow::Banner(code) => div()
                .child(self.render_share_banner(code, cx))
                .into_any_element(),
            ListRow::SyncFailed(error) => div()
                .mx_8()
                .debug_selector(|| "sync-failed".into())
                .child(widgets::warning_box(error))
                .into_any_element(),
            ListRow::Status => panel(self.render_status(cx)),
            ListRow::Card(place) => {
                let card = match self.packs[place].clone() {
                    Modpack::Local(local) => {
                        self.render_card(place, &local, None, cx).into_any_element()
                    }
                    Modpack::Both(local, cloud) => self
                        .render_card(place, &local, Some(&cloud), cx)
                        .into_any_element(),
                    Modpack::Cloud(cloud) => {
                        self.render_cloud_card(place, &cloud, cx).into_any_element()
                    }
                };
                panel(
                    div()
                        .pt_5()
                        .when(last, |this| this.pb_5())
                        .child(card)
                        .into_any_element(),
                )
            }
        }
    }

    /// The list's one item while it loads, failed or found nothing.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.local.read(cx).packs() {
            Loadable::Idle | Loadable::Loading => {
                status_row(widgets::circular_progress("progress").into_any_element())
            }
            Loadable::Failed(error) => status_row(
                v_flex()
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
            ),
            Loadable::Ready(_) => status_row(t("noModpacks").into_any_element()),
        }
    }
}

fn status_row(content: gpui::AnyElement) -> gpui::AnyElement {
    h_flex()
        .p_8()
        .justify_center()
        .text_color(theme::palette().text_muted)
        .child(content)
        .into_any_element()
}

/// The desktop app's `.input`: an `h-10` slate-700 pill.
fn pill<E: gpui::Styled>(control: E) -> E {
    control.h_10().rounded_full().bg(theme::palette().control)
}

impl Render for ModpacksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shared_frame = match self.view {
            View::Shared { .. } => self.shared_entrance.frame(window),
            View::List | View::Details { .. } => None,
        };
        if let Some(modpack) = self.sync_conflict.take() {
            let page = cx.entity();
            window.defer(cx, move |window, cx| {
                page.update(cx, |page, cx| page.confirm_sync_anyway(modpack, window, cx))
            });
        }
        self.sync_list(cx);
        if let View::Shared(shared) = &mut self.view {
            shared.prepare(false, window, cx);
        }
        if let Some((View::Shared(shared), _)) = &mut self.leaving {
            shared.prepare(true, window, cx);
        }
        let current = self.render_view(&self.view, false, cx);
        let Some((leaving, crossfade)) = &self.leaving else {
            return current;
        };
        // The browser's view transition: the old view fades out as the new
        // one fades in over it.
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(self.render_view(leaving, true, cx)),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(theme::palette().page)
                    .occlude()
                    .child(current)
                    .with_animation(
                        ("crossfade", *crossfade),
                        Animation::new(motion::CROSSFADE),
                        |this, progress| this.opacity(motion::CROSSFADE_EASE.ease(progress)),
                    ),
            )
            .into_any_element()
    }
}

impl ModpacksPage {
    fn render_view(&self, view: &View, leaving: bool, cx: &mut Context<Self>) -> AnyElement {
        match view {
            View::List => div()
                .size_full()
                .relative()
                .child(
                    list(
                        self.list.state.clone(),
                        cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
                    )
                    .size_full(),
                )
                .child(self.list.probe(cx.entity_id()))
                .vertical_scrollbar(&self.list.state)
                .into_any_element(),
            View::Details { view, .. } => view.clone().into_any_element(),
            View::Shared(shared) => self.render_shared(shared, leaving, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::{
        events::Progress,
        models::{InstalledMod, ModLoader},
    };

    fn modpack(name: &str, applied: bool, last_synced: i64) -> LocalModpack {
        LocalModpack {
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            is_applied: applied,
            last_synced,
            modpack_id: None,
            manifest_error: None,
        }
    }

    #[gpui::test]
    fn only_the_installed_modpacks_download_moves_its_progress(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = crate::test_app::open(dir.path(), cx, ModpacksPage::new);
        page.update(&mut cx, |page, cx| {
            let install = Op::Install {
                modpack: Box::new(modpack("Alpha", false, 0).into()),
                link: None,
            };
            page.ops.update(cx, |ops, cx| ops.preview([install], cx));
        });
        let mut shown_after = |modpack: &str, progress| {
            let modpack = modpack.to_string();
            let event = HostEvent::ModpackDownloadProgress { modpack, progress };
            crate::events::report(event, &mut cx);
            page.read_with(&cx, |page, _| page.install_progress)
        };

        assert_eq!(shown_after("Alpha", Progress::new(0.25)), Some(0.25));
        assert_eq!(shown_after("Beta", Progress::new(0.75)), Some(0.25));
        assert_eq!(shown_after("Beta", Progress::DONE), Some(0.25));
        assert_eq!(shown_after("Alpha", Progress::DONE), Some(0.99));
    }

    #[test]
    fn sync_needs_an_account_with_a_sync_limit() {
        let account = |limit| AccountInfo {
            id: "id".into(),
            name: "Alex".into(),
            email: "alex@example.com".into(),
            quadrant_sync_limit: limit,
            quadrant_share_limit: 50,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
        };
        assert!(sync_account(None).is_none());
        assert!(sync_account(Some(&account(0))).is_none());
        assert!(sync_account(Some(&account(10))).is_some());
    }

    #[test]
    fn metadata_line_counts_mods_and_hides_unsynced_dates() {
        let mut pack = modpack("Alpha Pack", false, 0);
        pack.mods.push(InstalledMod::minimal(
            "id".into(),
            quadrant_core::models::ModSource::Modrinth,
            "https://cdn.modrinth.com/x.jar".into(),
        ));
        assert_eq!(metadata_line(&pack), "1.21.1 | Fabric | 1 Mod(s)");
        pack.last_synced = 1_700_000_000_000;
        assert!(metadata_line(&pack).contains("| Local version: "));
    }
}
