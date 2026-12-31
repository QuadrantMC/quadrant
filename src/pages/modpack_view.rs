//! One local modpack's mods: the Current modpack page shows the applied pack
//! in it, and a pack's Details on the Apply page opens it, or its page as a tab
//! while the launcher is shown. A header with the pack's summary, the update
//! check, the identification and the upload of unknown files, then the mods'
//! [`ModCards`].

use std::{cmp::Reverse, sync::Arc};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Rems, Render, SharedString,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
#[cfg(feature = "launcher")]
use gpui_component::h_flex;
use gpui_component::{Icon, v_flex};
use quadrant_core::{
    account::id::AccountInfo,
    download::download_file_name,
    install::FileChoice,
    models::{LocalModpack, UniversalModFile},
};
use quadrant_host::QuadrantHost;

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    installs::{InstallRequest, Installs, ModOp, Running},
    loadable::Loadable,
    local_packs::LocalPacks,
    mod_catalog::ModCatalog,
    motion::{PART, arriving},
    ops::{self, Ended, InFlight},
    pages::{
        mod_cards::{ModCards, PackView},
        mod_grid,
        mod_ui::{CardPress, CardStatus, ModCard, Offer, waiting},
        mod_uploads::UnknownModUploads,
        pack_ui::{
            Back, Badge, about, back_button, changeable, facts, header_bar, header_notes,
            sync_dates, unreadable_notice,
        },
    },
    session::Session,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button},
};

mod checks;
mod update_all;

use checks::{Unknown, Updates, check_updates, identify};

/// What the view lists. Leaving a mode drops what it was still looking up.
enum Mode {
    /// The manifest's mods. While `stale`, the cards aren't those: the next
    /// frame deals them, so a view that isn't shown costs nothing.
    Mods {
        stale: bool,
    },
    /// The mods with an update, which are the cards once they are found.
    Updates(Lookup<()>),
    Identify(Lookup<Vec<Unknown>>),
    /// The unknown jars, to upload to Quadrant.
    Uploads(Entity<UnknownModUploads>),
}

/// What the mods' providers were asked, and their answer.
struct Lookup<T> {
    found: Loadable<T>,
    /// The mods changed since it began, which the answer may still list.
    changed: Vec<String>,
    _task: Task<()>,
}

impl<T> Lookup<T> {
    /// Asks, and hands the view the answer unless it left the mode by then.
    fn start<A, F>(
        ask: impl FnOnce(QuadrantHost) -> F,
        answered: fn(&mut ModpackView, anyhow::Result<A>, &mut Context<ModpackView>),
        cx: &mut Context<ModpackView>,
    ) -> Self
    where
        A: Send + 'static,
        F: Future<Output = anyhow::Result<A>> + Send + 'static,
    {
        let answer = Backend::global(cx).run(cx, ask);
        Self {
            found: Loadable::Loading,
            changed: Vec::new(),
            _task: cx.spawn(async move |this, cx| {
                let answer = answer.await;
                let _ = this.update(cx, |this, cx| answered(this, answer, cx));
            }),
        }
    }

    fn draw(&self, found: impl FnOnce(&T) -> AnyElement) -> AnyElement {
        let loading = matches!(self.found, Loadable::Idle | Loadable::Loading);
        let content = match &self.found {
            Loadable::Ready(answer) => found(answer),
            Loadable::Failed(error) => waiting(widgets::failed_state(error).into_any_element()),
            Loadable::Idle | Loadable::Loading => {
                waiting(widgets::circular_progress("progress").into_any_element())
            }
        };
        let content = div().debug_selector(|| "answer".into()).child(content);
        arriving(content, "answer", !loading, PART).into_any_element()
    }
}

/// Whether the header offers to upload `modpack`'s unknown jars: to an
/// account that may upload, while there are some, and while the panel is
/// open, so it stays closable once the last one is uploaded.
fn offers_uploads(modpack: &LocalModpack, account: Option<&AccountInfo>, open: bool) -> bool {
    open || (modpack.unknown_mods && account.is_some_and(|account| account.can_upload_mods))
}

/// The modpack's mods as cards, most downloaded first.
fn installed_cards(modpack: &LocalModpack) -> Vec<ModCard> {
    let mut cards: Vec<ModCard> = modpack
        .mods
        .iter()
        .map(|installed| ModCard::installed(installed, Offer::Delete))
        .collect();
    cards.sort_by_key(|card| Reverse(card.project.download_count));
    cards
}

/// Where else a pack is, as the list says too.
#[derive(Clone, Default, PartialEq)]
pub struct Elsewhere {
    /// When its Quadrant Sync copy was synced, if it has one.
    pub synced_at: Option<DateTime<Utc>>,
    /// Who shares that copy, and what can be done with it.
    pub sync_panel: Option<AnyView>,
    /// The Prism Launcher instances it is applied to, in a sentence.
    pub prism: Option<SharedString>,
}

/// What is over the mods.
#[derive(PartialEq)]
pub enum Head {
    /// What the pack is.
    Alone,
    /// Also the way back, and where else the pack is.
    Details(Elsewhere),
    /// Only what is about the mods. The page that this is a tab of has the rest.
    #[cfg(feature = "launcher")]
    Tab(Elsewhere),
}

/// What the header says of `modpack`, of which it counts `mods`. Only Details
/// say where `elsewhere` it is.
fn details(
    modpack: &LocalModpack,
    elsewhere: Option<&Elsewhere>,
    mods: usize,
) -> impl IntoElement + use<> {
    let in_sync = elsewhere.and_then(|elsewhere| elsewhere.synced_at);
    let synced = match elsewhere {
        Some(_) => in_sync.is_some(),
        None => modpack.synced_at().is_some(),
    };
    let badges = [
        (modpack.is_applied, Badge::Applied),
        (elsewhere.is_some(), Badge::Local),
        (synced, Badge::Synced),
    ];
    let badges = badges
        .into_iter()
        .filter(|(has, _)| *has)
        .map(|(_, badge)| badge.element());
    let prism = elsewhere.and_then(|elsewhere| elsewhere.prism.clone());
    about(
        &modpack.name,
        facts(modpack.mod_loader, &modpack.version, Some(mods)),
        badges,
        sync_dates(modpack, in_sync).into_iter().chain(prism),
    )
}

pub struct ModpackView {
    modpack: Arc<LocalModpack>,
    head: Head,
    mode: Mode,
    cards: ModCards,
    installs: Entity<Installs>,
    /// Who is signed in, which decides whether uploads are offered.
    session: Entity<Session>,
    /// The upload panel once it was opened. Closed, it still ends the file it
    /// was at and says how that went.
    uploads: Option<Entity<UnknownModUploads>>,
}

impl EventEmitter<Back> for ModpackView {}

impl ModpackView {
    /// Follows its pack's manifest in [`LocalPacks`] for as long as it lives.
    pub fn new(
        modpack: Arc<LocalModpack>,
        head: Head,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let installs = Installs::global(cx);
        cx.observe(&installs, |_, _, cx| cx.notify()).detach();
        let ops = InFlight::<ModOp>::global(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<ModOp>, cx| {
            if ended.result.is_ok() {
                this.settle(&ended.op, cx);
                cx.notify();
            }
        })
        .detach();
        let session = Session::global(cx);
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |this, packs, cx| {
            if let Some(modpack) = packs.read(cx).named(&this.modpack.name)
                && !Arc::ptr_eq(modpack, &this.modpack)
            {
                this.modpack = modpack.clone();
                if let Mode::Mods { stale } = &mut this.mode {
                    *stale = true;
                }
                this.drop_updated(cx);
                cx.notify();
            }
        })
        .detach();
        Self {
            modpack,
            head,
            mode: Mode::Mods { stale: true },
            cards: ModCards::new(window, cx),
            installs,
            session,
            uploads: None,
        }
    }

    pub fn modpack(&self) -> &Arc<LocalModpack> {
        &self.modpack
    }

    pub fn show_head(&mut self, head: Head, cx: &mut Context<Self>) {
        if self.head != head {
            self.head = head;
            cx.notify();
        }
    }

    /// Whether there is something to search in what the view lists.
    fn searchable(&self) -> bool {
        match self.mode {
            Mode::Mods { .. } | Mode::Updates(_) => !self.modpack.mods.is_empty(),
            Mode::Identify(_) => true,
            Mode::Uploads(_) => false,
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searchable() {
            self.cards.focus_search(window, cx);
        }
    }

    /// Plays the cards' entrance again as the view's page is shown again.
    pub fn replay_entrance(&mut self, cx: &mut Context<Self>) {
        self.cards.replay_entrance();
        cx.notify();
    }

    /// Goes back to the list of mods.
    fn show_mods(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Mods { stale: true };
        self.replay_entrance(cx);
    }

    /// Lists something else, which has no cards yet.
    fn enter(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.cards.show(Vec::new(), cx);
        cx.notify();
    }

    /// The Update button: checks every mod, or goes back to the list.
    pub fn toggle_updates(&mut self, cx: &mut Context<Self>) {
        if let Mode::Updates(_) = self.mode {
            self.show_mods(cx);
            return;
        }
        self.close_uploads(cx);
        let modpack = self.modpack.clone();
        let ask = |host| check_updates(host, modpack);
        let lookup = Lookup::start(ask, Self::checked, cx);
        self.enter(Mode::Updates(lookup), cx);
    }

    fn checked(&mut self, answer: anyhow::Result<Updates>, cx: &mut Context<Self>) {
        let Mode::Updates(lookup) = &mut self.mode else {
            return;
        };
        match answer {
            Ok(Updates {
                listed: mut updates,
                unchecked,
                error,
            }) => {
                updates.retain(|card| {
                    !lookup.changed.contains(&card.project.id) && is_listed(card, &self.modpack)
                });
                let all_checked = error.is_none();
                if let Some(error) = error {
                    let amount = unchecked.to_string();
                    let values = [("amount", amount.as_str()), ("error", &error)];
                    let text = t_with("modUpdatesUnchecked", &values);
                    snackbar::show(cx, SnackbarKind::Error, text);
                }
                if updates.is_empty() {
                    if all_checked {
                        snackbar::show(cx, SnackbarKind::Neutral, t("allModsUpToDate"));
                    }
                    self.show_mods(cx);
                    return;
                }
                lookup.found = Loadable::Ready(());
                let catalog = ModCatalog::global(cx);
                let catalog = catalog.read(cx);
                updates.sort_by_key(|card| Reverse(catalog.record(&card.project).download_count));
                self.cards.show(updates, cx);
            }
            Err(error) => lookup.found = Loadable::Failed(describe(error)),
        }
        self.replay_entrance(cx);
    }

    /// Drops the updates that aren't any more, because the mod was deleted or
    /// updated since the check, and goes back to the list after the last one.
    fn drop_updated(&mut self, cx: &mut Context<Self>) {
        let Mode::Updates(Lookup {
            found: Loadable::Ready(()),
            ..
        }) = self.mode
        else {
            return;
        };
        let modpack = self.modpack.clone();
        self.cards.retain(|card| is_listed(card, &modpack));
        if self.cards.cards().is_empty() {
            self.show_mods(cx);
        }
    }

    pub fn toggle_identify(&mut self, cx: &mut Context<Self>) {
        if let Mode::Identify(_) = self.mode {
            self.show_mods(cx);
            return;
        }
        self.close_uploads(cx);
        let modpack = self.modpack.name.clone();
        let ask = |host| identify(host, modpack);
        let lookup = Lookup::start(ask, Self::identified, cx);
        self.enter(Mode::Identify(lookup), cx);
    }

    fn identified(&mut self, answer: anyhow::Result<Vec<Unknown>>, cx: &mut Context<Self>) {
        if let Mode::Identify(lookup) = &mut self.mode {
            lookup.found = Loadable::from_result(answer);
        }
        self.drop_identified(cx);
        self.replay_entrance(cx);
    }

    /// Drops the files identified by now, and goes back to the list after the
    /// last one.
    fn drop_identified(&mut self, cx: &mut Context<Self>) {
        let Mode::Identify(Lookup {
            found: Loadable::Ready(unknowns),
            changed,
            ..
        }) = &mut self.mode
        else {
            return;
        };
        unknowns.retain(|unknown| {
            let mut mods = unknown.proposals.iter().map(|card| &card.project.id);
            !mods.any(|id| changed.contains(id))
        });
        if unknowns.is_empty() {
            self.show_mods(cx);
        }
    }

    /// The upload button: opens the panel, or goes back to the list.
    pub fn toggle_uploads(&mut self, cx: &mut Context<Self>) {
        if let Mode::Uploads(_) = self.mode {
            self.close_uploads(cx);
            return;
        }
        let panel = match &self.uploads {
            Some(panel) => {
                panel.update(cx, |panel, cx| panel.reopen(cx));
                panel.clone()
            }
            None => {
                let name = self.modpack.name.clone();
                let panel = cx.new(|cx| UnknownModUploads::new(name, cx));
                self.uploads.insert(panel).clone()
            }
        };
        self.enter(Mode::Uploads(panel), cx);
    }

    /// Goes back to the list from the upload panel and closes it. A batch
    /// stops after its file in flight.
    pub fn close_uploads(&mut self, cx: &mut Context<Self>) {
        if let Mode::Uploads(panel) = &self.mode {
            panel.update(cx, |panel, cx| panel.close(cx));
            self.show_mods(cx);
        }
    }

    /// Drops what a finished change to a mod of this modpack made stale from
    /// the updates or the unknown files, and from an answer still to come.
    fn settle(&mut self, op: &ModOp, cx: &mut Context<Self>) {
        match (op, &mut self.mode) {
            (ModOp::Install(request), Mode::Updates(lookup))
                if request.is_update() && request.modpack.as_ref() == Some(&self.modpack.name) =>
            {
                lookup.changed.push(request.id.clone());
                self.cards.retain(|card| card.project.id != request.id);
                self.drop_updated(cx);
            }
            (ModOp::Register { modpack, id, .. }, Mode::Identify(lookup))
                if *modpack == self.modpack.name =>
            {
                lookup.changed.push(id.clone());
                self.drop_identified(cx);
            }
            _ => {}
        }
    }

    /// What runs on the mod `id` of this modpack.
    pub fn running(&self, id: &str, cx: &App) -> Option<Running> {
        self.installs
            .read(cx)
            .running(id, Some(&self.modpack.name), cx)
    }

    /// The unknown files the search finds.
    fn found_files<'a>(&self, unknowns: &'a [Unknown], cx: &App) -> Vec<&'a Unknown> {
        let query = self.cards.query(cx);
        unknowns
            .iter()
            .filter(|unknown| query.finds(&unknown.file_name, &unknown.proposals))
            .collect()
    }

    /// Each found file over the mods it may be.
    fn draw_files(
        &self,
        unknowns: &[Unknown],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let found = self.found_files(unknowns, cx);
        if found.is_empty() {
            return self.cards.no_match(cx);
        }
        let columns = mod_grid::modpack_columns(window.viewport_size().width) as u16;
        let mut index = 0;
        let mut files = v_flex();
        for unknown in found {
            let mut proposals = div().mt_8().w_full().grid().grid_cols(columns).gap_4();
            for card in &unknown.proposals {
                let status = self.status(card, cx);
                proposals = proposals.child(self.cards.card(index, card, status, None, cx));
                index += 1;
            }
            files = files.child(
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
                    .child(proposals),
            );
        }
        files.into_any_element()
    }

    /// Whether an update was found that isn't being installed yet.
    fn has_updates(&self, cx: &App) -> bool {
        self.cards.cards().iter().any(|card| {
            matches!(card.offer, Offer::Update(_)) && self.running(&card.project.id, cx).is_none()
        })
    }

    /// Asks which of the found updates to install.
    pub fn ask_update_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        update_all::ask(self.updates(cx), window, cx);
    }

    /// The updates found that aren't being installed yet.
    fn updates(&self, cx: &mut App) -> Vec<update_all::Update> {
        let catalog = ModCatalog::global(cx);
        let catalog = catalog.read(cx);
        let cards = self.cards.cards().iter();
        cards
            .filter(|card| self.running(&card.project.id, cx).is_none())
            .filter_map(|card| {
                let Offer::Update(file) = &card.offer else {
                    return None;
                };
                let mut mods = self.modpack.mods.iter();
                let installed = mods.find(|installed| installed.id == card.project.id)?;
                let from = download_file_name(&installed.download_url).unwrap_or_default();
                Some(update_all::Update {
                    name: catalog.record(&card.project).name.clone().into(),
                    from: from.into(),
                    from_url: installed.download_url.clone(),
                    to: file.file_name.clone().into(),
                    request: update_request(card, file, &self.modpack.name),
                })
            })
            .collect()
    }

    /// The header's buttons, for a pack whose manifest can be changed.
    fn actions(&self, cx: &mut Context<Self>) -> Vec<Button> {
        if !changeable(&self.modpack) {
            return Vec::new();
        }
        let account = self.session.read(cx).signed_in();
        let uploading = matches!(self.mode, Mode::Uploads(_));
        let uploads = offers_uploads(&self.modpack, account, uploading);
        let update = match self.mode {
            Mode::Updates(_) => {
                widgets::pill_button("updates", Tone::Control, t("backToMods"), None, cx)
                    .icon(Icon::new(MdIcon::ArrowBack).size_5())
            }
            _ => {
                let icon = Some(MdIcon::Update);
                widgets::pill_button("updates", Tone::Primary, t("update"), icon, cx)
            }
        }
        .on_click(cx.listener(|this, _, _, cx| this.toggle_updates(cx)));
        let identify = self.modpack.unknown_mods.then(|| {
            widgets::pill_button(
                "identify",
                Tone::Control,
                t("identifyUnknownMods"),
                Some(MdIcon::PermIdentity),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_identify(cx)))
        });
        let upload = uploads.then(|| {
            widgets::pill_button(
                "upload-unknown",
                Tone::Control,
                t("uploadUnknownMods"),
                Some(MdIcon::CloudUpload),
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_uploads(cx)))
        });
        let name = self.modpack.name.clone();
        let of_all = move |op: &ModOp| match op {
            ModOp::Install(request) => {
                request.one_of_many && request.modpack.as_ref() == Some(&name)
            }
            _ => false,
        };
        let updating = InFlight::is_any(cx, &of_all);
        let all = (updating || self.has_updates(cx)).then(|| {
            let button =
                widgets::pill_button("update-all", Tone::Positive, t("updateAll"), None, cx)
                    .debug_selector(|| "update-all".into());
            ops::opener(button, of_all, Self::ask_update_all, cx)
        });
        [all, Some(update), identify, upload]
            .into_iter()
            .flatten()
            .collect()
    }
}

impl PackView for ModpackView {
    fn mod_cards(&self) -> &ModCards {
        &self.cards
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let cards = self.cards.cards();
        let mods = match &self.mode {
            Mode::Updates(Lookup {
                found: Loadable::Ready(()),
                ..
            }) => cards
                .iter()
                .filter(|card| matches!(card.offer, Offer::Update(_)))
                .count(),
            _ => self.modpack.mods.len(),
        };
        let counts = match &self.mode {
            Mode::Identify(Lookup {
                found: Loadable::Ready(unknowns),
                ..
            }) => Some((self.found_files(unknowns, cx).len(), unknowns.len())),
            _ => self.cards.counts(),
        };
        let elsewhere = match &self.head {
            Head::Alone => None,
            Head::Details(elsewhere) => Some(elsewhere),
            #[cfg(feature = "launcher")]
            Head::Tab(elsewhere) => Some(elsewhere),
        };
        // Taking the synced copy changes the mods, not the updates or files
        // found among them.
        let sync_panel = elsewhere
            .filter(|_| matches!(self.mode, Mode::Mods { .. }))
            .and_then(|elsewhere| elsewhere.sync_panel.clone());
        let actions = self.actions(cx);
        let bar = match &self.head {
            #[cfg(feature = "launcher")]
            Head::Tab(_) => {
                let bar = h_flex().ml_2().mr_4().flex_wrap().gap_2();
                let bar = bar.when(!actions.is_empty(), |bar| bar.mb_4());
                bar.children(actions)
            }
            _ => header_bar(
                elsewhere
                    .is_some()
                    .then(|| back_button("backToModpacks", cx)),
                details(&self.modpack, elsewhere, mods),
                actions,
            )
            .debug_selector(|| "pack-header".into())
            .children(header_notes(unreadable_notice(&self.modpack))),
        };
        let below = v_flex()
            .w_full()
            .children(sync_panel)
            .when(self.searchable(), |this| {
                this.child(self.cards.search_bar(counts, cx))
            });
        v_flex().w_full().child(bar).child(below).into_any_element()
    }

    fn empty(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.cards.cards().is_empty() {
            return self.cards.no_match(cx);
        }
        match &self.mode {
            Mode::Mods { .. } => waiting("-".into_any_element()),
            Mode::Updates(lookup) => lookup.draw(|()| div().into_any_element()),
            Mode::Identify(lookup) => lookup.draw(|unknowns| self.draw_files(unknowns, window, cx)),
            Mode::Uploads(panel) => div()
                .ml_2()
                .mr_4()
                .mb_12()
                .child(panel.clone())
                .into_any_element(),
        }
    }

    fn gap(&self) -> Rems {
        match self.mode {
            Mode::Updates(_) => rems(1.5),
            _ => rems(1.),
        }
    }

    fn status(&self, card: &ModCard, cx: &App) -> CardStatus {
        CardStatus {
            running: self.running(&card.project.id, cx),
            ..CardStatus::default()
        }
    }

    fn press(&mut self, press: CardPress, card: &ModCard, cx: &mut Context<Self>) {
        let modpack = self.modpack.name.clone();
        let project = &card.project;
        let id = project.id.clone();
        let source = project.source.clone();
        let op = match (press, card.offer.clone()) {
            (CardPress::Delete, _) => ModOp::Delete { modpack, id },
            (CardPress::Primary(_), Offer::Update(file)) => {
                ModOp::Install(update_request(card, &file, &modpack))
            }
            (CardPress::Select, Offer::Select { download_url }) => ModOp::Register {
                modpack,
                id,
                source,
                download_url,
            },
            _ => return,
        };
        InFlight::start(op, cx);
    }
}

/// Whether a check for updates of `modpack` still lists `card`: the mod is in
/// it, and not as the newer file.
fn is_listed(card: &ModCard, modpack: &LocalModpack) -> bool {
    let mut mods = modpack.mods.iter();
    let installed = mods.find(|installed| installed.id == card.project.id);
    installed.is_some_and(|installed| {
        !matches!(&card.offer, Offer::Update(file) if file.download_url == installed.download_url)
    })
}

/// Installs the newer `file` of `card`'s mod into `modpack`.
fn update_request(card: &ModCard, file: &UniversalModFile, modpack: &str) -> InstallRequest {
    InstallRequest {
        id: card.project.id.clone(),
        source: card.project.source.clone(),
        mod_type: card.project.mod_type,
        file: FileChoice::Resolved(file.clone()),
        modpack: Some(modpack.into()),
        content_location: None,
        extras: Vec::new(),
        one_of_many: false,
        is_quick: false,
    }
}

impl Render for ModpackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Mode::Mods { stale } = &mut self.mode
            && std::mem::take(stale)
        {
            self.cards.show(installed_cards(&self.modpack), cx);
        }
        self.cards.render(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{motion::Entrance, pages::mod_ui::Primary, test_app};
    use gpui::px;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource, ModType};

    #[test]
    fn uploads_are_offered_only_to_an_account_that_may_upload() {
        let mut modpack =
            crate::pages::search::logic::tests::modpack("Pack", "1.21.1", ModLoader::Fabric);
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
            features: Vec::new(),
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
        let card = ModCard::installed(&installed, Offer::Delete);
        let uploaded = &card.project;

        assert_eq!(uploaded.name, "Mine.jar");
        assert_eq!(uploaded.url, "");
        crate::i18n::tests::in_locale(crate::i18n::Locale::English, || {
            assert_eq!(
                crate::pages::mod_ui::source_label(&uploaded.source),
                "Uploaded"
            );
        });
    }

    fn installed(id: &str, name: &str, downloads: i64) -> InstalledMod {
        let mut entry = InstalledMod::minimal(
            id.into(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/{name}.jar"),
        );
        entry.name = name.into();
        entry.slug = name.to_lowercase();
        entry.mod_type = ModType::Mod.into();
        entry.download_count = downloads;
        entry
    }

    #[test]
    fn cards_come_from_the_manifest_most_downloaded_first() {
        let mut pack =
            crate::pages::search::logic::tests::modpack("Alpha", "1.21.1", ModLoader::Fabric);
        pack.mods = vec![installed("a", "Lithium", 10), installed("b", "Sodium", 99)];
        let cards = installed_cards(&pack);
        assert_eq!(cards[0].project.name, "Sodium");
        assert_eq!(cards[0].project.url, "https://modrinth.com/mod/sodium");
        assert!(matches!(cards[0].offer, Offer::Delete));
    }

    #[gpui::test]
    fn a_check_that_was_left_says_nothing_when_it_ends(cx: &mut gpui::TestAppContext) {
        for toggle in [ModpackView::toggle_identify, ModpackView::toggle_updates] {
            let dir = tempfile::tempdir().unwrap();
            let (view, mut cx) = open_alpha(dir.path(), &[], cx);
            view.update(&mut cx, |view, cx| {
                toggle(view, cx);
                toggle(view, cx);
                *view.cards.entrance() = Entrance::default();
            });
            for _ in 0..20 {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);
            view.update(&mut cx, |view, _| {
                let playing = view.cards.entrance().playing();
                assert!(!playing, "the mods came in again");
            });
        }
    }

    #[gpui::test]
    fn a_check_that_finds_nothing_says_so_and_shows_the_mods(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut modpack = alpha(&["sodium"]);
        // An uploaded file is never checked.
        modpack.mods[0].source = ModSource::Quadrant;
        let (view, mut cx) = open(dir.path(), modpack, cx);
        view.update(&mut cx, |view, cx| view.toggle_updates(cx));
        crate::test_app::wait_for(&mut cx, "the check", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        assert_eq!(
            cx.update(|_, cx| snackbar::text(cx)),
            Some(t("allModsUpToDate"))
        );
        assert_eq!(drawn(&mut cx), ["mod-sodium"]);
    }

    #[gpui::test]
    fn a_check_that_fails_says_so(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut modpack = alpha(&["sodium", "iris"]);
        // No provider is asked about an id that can't be one.
        modpack.mods[0] = InstalledMod {
            name: "Sodium".into(),
            source: ModSource::Modrinth,
            id: "..".into(),
            ..modpack.mods[0].clone()
        };
        modpack.mods[1].source = ModSource::Quadrant;
        let (view, mut cx) = open(dir.path(), modpack, cx);
        view.update(&mut cx, |view, cx| view.toggle_updates(cx));
        crate::test_app::wait_for(&mut cx, "the check", |cx| {
            cx.update(|_, cx| snackbar::text(cx)).is_some()
        });
        let text = cx.update(|_, cx| snackbar::text(cx)).unwrap();
        assert!(text.contains("couldn't check 1 of the mods"), "{text}");
    }

    /// The pack "Alpha" of mods from links, which no provider is asked about.
    fn alpha(mods: &[&str]) -> LocalModpack {
        let mut modpack =
            crate::pages::search::logic::tests::modpack("Alpha", "1.21.1", ModLoader::Fabric);
        modpack.mods = mods
            .iter()
            .map(|id| {
                let link = format!("https://example.com/{id}.jar");
                InstalledMod::minimal(id.to_string(), ModSource::Online, link)
            })
            .collect();
        modpack
    }

    fn open_alpha(
        dir: &std::path::Path,
        mods: &[&str],
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<ModpackView>, gpui::VisualTestContext) {
        open(dir, alpha(mods), cx)
    }

    fn open(
        dir: &std::path::Path,
        modpack: LocalModpack,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<ModpackView>, gpui::VisualTestContext) {
        let (view, cx) = crate::test_app::open(dir, cx, |window, cx| {
            ModpackView::new(Arc::new(modpack), Head::Alone, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1082.), px(900.)));
        cx.run_until_parked();
        (view, cx)
    }

    fn drawn(cx: &mut gpui::VisualTestContext) -> Vec<&'static str> {
        ["mod-sodium", "mod-iris", "mod-jei", "no-matching-mods"]
            .into_iter()
            .filter(|each| cx.debug_bounds(each).is_some())
            .collect()
    }

    #[gpui::test]
    fn the_mods_come_in_from_the_first_on_screen(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..40).map(|index| format!("m{index:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (view, mut cx) = open_alpha(dir.path(), &names, cx);
        let cx = &mut cx;
        test_app::at_rest(cx);
        cx.simulate_event(gpui::ScrollEvent {
            position: gpui::point(px(400.), px(500.)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-1000.))),
            ..Default::default()
        });
        test_app::at_rest(cx);
        // Two columns.
        let first = view.read_with(cx, |view, _| view.cards.first_card());
        assert!(first > 3 && first % 2 == 0, "{first}");
        let tops = |cx: &mut gpui::VisualTestContext| {
            [first, first + 1, first + 2].map(|card| {
                let name: &'static str = format!("mod-m{card:02}").leak();
                f32::from(cx.debug_bounds(name).expect(name).top())
            })
        };
        let rest = tops(cx);
        view.update(cx, |view, cx| view.replay_entrance(cx));
        cx.run_until_parked();
        assert_eq!(tops(cx), rest.map(|top| top + 24.));
        assert!(test_app::frame(cx, std::time::Duration::from_millis(60)));
        let [one, two, three] = tops(cx);
        let below = [one - rest[0], two - rest[1], three - rest[2]];
        assert!(below[0] < below[1] && below[1] < below[2], "{below:?}");
        assert!(below[0] > 0. && below[0] < 24.);
        test_app::at_rest(cx);
        assert_eq!(tops(cx), rest);
        let asked = test_app::frame(cx, std::time::Duration::from_millis(50));
        assert!(!asked, "nothing asks for frames");
    }

    #[gpui::test]
    fn the_search_box_picks_the_cards(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["sodium", "iris"], cx);
        assert_eq!(drawn(&mut cx), ["mod-sodium", "mod-iris"]);
        view.update_in(&mut cx, |view, window, cx| {
            window.activate_window();
            view.focus_search(window, cx);
        });
        for (typed, found) in [("iri", "mod-iris"), ("create", "no-matching-mods")] {
            cx.simulate_keystrokes("secondary-a backspace");
            cx.simulate_input(typed);
            cx.run_until_parked();
            assert_eq!(drawn(&mut cx), [found], "{typed}");
        }
        let clear = cx.debug_bounds("clear-mod-search").unwrap().center();
        cx.simulate_click(clear, Default::default());
        cx.run_until_parked();
        assert_eq!(drawn(&mut cx), ["mod-sodium", "mod-iris"]);
    }

    #[gpui::test]
    fn the_cards_follow_the_packs_manifest(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open_alpha(dir.path(), &["sodium", "iris"], cx);
        cx.update(|_, cx| {
            LocalPacks::global(cx).update(cx, |packs, cx| {
                packs.found(Ok(vec![alpha(&["iris", "jei"])]), cx)
            });
        });
        cx.run_until_parked();
        assert_eq!(drawn(&mut cx), ["mod-iris", "mod-jei"]);
    }

    /// Ends `op` as if it had gone well.
    fn end(op: ModOp, cx: &mut gpui::VisualTestContext) {
        cx.update(|_, cx| {
            InFlight::<ModOp>::global(cx).update(cx, |_, cx| {
                cx.emit(Ended {
                    op,
                    result: Ok(None),
                })
            });
        });
        cx.run_until_parked();
    }

    fn update(id: &str) -> ModOp {
        ModOp::Install(InstallRequest {
            id: id.into(),
            source: ModSource::Online,
            mod_type: ModType::Mod,
            file: FileChoice::Resolved(UniversalModFile {
                id: None,
                file_name: format!("{id}.jar"),
                download_url: format!("https://example.com/{id}.jar"),
                sha1: String::new(),
                sha512: None,
                size: 0,
            }),
            modpack: Some("Alpha".into()),
            content_location: None,
            extras: Vec::new(),
            one_of_many: false,
            is_quick: false,
        })
    }

    fn register(id: &str) -> ModOp {
        ModOp::Register {
            modpack: "Alpha".into(),
            id: id.into(),
            source: ModSource::Online,
            download_url: format!("https://example.com/{id}.jar"),
        }
    }

    /// A lookup whose answer the test gives.
    fn asked<T>() -> Lookup<T> {
        Lookup {
            found: Loadable::Loading,
            changed: Vec::new(),
            _task: Task::ready(()),
        }
    }

    #[gpui::test]
    fn an_answer_comes_in_for_the_spinner(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["sodium"], cx);
        crate::test_app::at_rest(&mut cx);
        view.update(&mut cx, |view, cx| view.enter(Mode::Updates(asked()), cx));
        crate::test_app::at_rest(&mut cx);
        view.update(&mut cx, |view, cx| {
            view.checked(Err(anyhow::anyhow!("offline")), cx)
        });
        let from = crate::test_app::comes_in("answer", &mut cx);
        assert!((from - 8.).abs() < 1., "{from}");
    }

    #[gpui::test]
    fn an_updated_mod_leaves_the_updates_but_stays_in_the_pack(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["sodium", "iris", "jei"], cx);
        view.update(&mut cx, |view, cx| view.enter(Mode::Updates(asked()), cx));
        end(update("sodium"), &mut cx);
        assert!(drawn(&mut cx).is_empty(), "the check still runs");
        view.update(&mut cx, |view, cx| {
            let listed = installed_cards(&view.modpack);
            let found = Updates {
                listed,
                ..Updates::default()
            };
            view.checked(Ok(found), cx)
        });
        cx.run_until_parked();
        assert_eq!(drawn(&mut cx), ["mod-iris", "mod-jei"]);
        end(update("iris"), &mut cx);
        assert_eq!(drawn(&mut cx), ["mod-jei"]);
        end(update("jei"), &mut cx);
        let all = ["mod-sodium", "mod-iris", "mod-jei"];
        assert_eq!(drawn(&mut cx), all, "the pack's mods are back");
    }

    #[gpui::test]
    fn an_update_goes_with_its_mod(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["sodium", "iris", "jei"], cx);
        let now = |mods: LocalModpack, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                LocalPacks::global(cx).update(cx, |packs, cx| packs.found(Ok(vec![mods]), cx))
            });
            cx.run_until_parked();
        };
        view.update(&mut cx, |view, cx| {
            view.enter(Mode::Updates(asked()), cx);
            let listed = ["sodium", "iris", "jei"].map(|id| {
                let ModOp::Install(InstallRequest {
                    file: FileChoice::Resolved(mut file),
                    ..
                }) = update(id)
                else {
                    unreachable!()
                };
                file.download_url = format!("https://example.com/{id}-2.jar");
                let mods = &view.modpack.mods;
                let entry = mods.iter().find(|each| each.id == id).unwrap();
                ModCard::installed(entry, Offer::Update(file))
            });
            let found = Updates {
                listed: listed.into(),
                ..Updates::default()
            };
            view.checked(Ok(found), cx);
        });
        cx.run_until_parked();
        assert_eq!(drawn(&mut cx), ["mod-sodium", "mod-iris", "mod-jei"]);
        // Sodium was deleted, and Iris is the newer file by now.
        let mut pack = alpha(&["iris", "jei"]);
        pack.mods[0].download_url = "https://example.com/iris-2.jar".into();
        now(pack, &mut cx);
        assert_eq!(drawn(&mut cx), ["mod-jei"]);
        now(alpha(&["iris"]), &mut cx);
        assert_eq!(drawn(&mut cx), ["mod-iris"], "the pack's mods are back");
    }

    #[gpui::test]
    fn pressing_update_installs_the_found_file_into_the_pack(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["sodium"], cx);
        let ModOp::Install(wanted) = update("sodium") else {
            unreachable!()
        };
        let FileChoice::Resolved(file) = wanted.file.clone() else {
            unreachable!()
        };
        view.update(&mut cx, |view, cx| {
            let card = ModCard::installed(&view.modpack.mods[0], Offer::Update(file));
            view.press(CardPress::Primary(Primary::Update), &card, cx);
            let ops = InFlight::<ModOp>::global(cx);
            let started: Vec<_> = ops.read(cx).iter().collect();
            assert!(matches!(started[..], [ModOp::Install(request)] if *request == wanted));
        });
    }

    #[gpui::test]
    fn an_identified_file_leaves_the_unknown_ones(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (view, mut cx) = open_alpha(dir.path(), &["jei"], cx);
        view.update(&mut cx, |view, cx| view.enter(Mode::Identify(asked()), cx));
        end(register("sodium"), &mut cx);
        view.update(&mut cx, |view, cx| {
            let files = ["sodium", "iris"].map(|id| Unknown {
                file_name: format!("{id}.jar"),
                proposals: installed_cards(&alpha(&[id])),
            });
            view.identified(Ok(files.into()), cx);
        });
        cx.run_until_parked();
        assert_eq!(drawn(&mut cx), ["mod-iris"]);
        end(register("iris"), &mut cx);
        assert_eq!(drawn(&mut cx), ["mod-jei"], "the pack's mods are back");
    }
}
