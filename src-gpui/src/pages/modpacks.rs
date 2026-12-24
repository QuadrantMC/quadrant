//! The Apply page: the list of modpacks, or one modpack's mods, after
//! `ApplyPage` in the desktop app. Each part is a file with its own state: the
//! list (`list`) of cards (`cards`, with the menus of `prism` and
//! `sync_panel`), the account's cloud packs (`cloud`), the dialogs that make
//! and edit a modpack (`form`), installing one (`install`, `review`), and the
//! changes they all start (`op`).

use std::{rc::Rc, sync::Arc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Entity,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled,
    Subscription, Task, Window, div,
};
use quadrant_core::{account::quadrant_sync::Modpack, models::LocalModpack};

use crate::{
    backend::Backend,
    dialog::{self, Ask},
    i18n::{t, t_with},
    local_packs::{LocalPacks, Watch},
    mod_catalog::ModCatalog,
    motion,
    ops::{Ended, InFlight},
    pages::modpack_view::{Back, ModpackView},
    theme,
};

mod cards;
mod cloud;
mod details;
mod form;
mod install;
mod list;
mod op;
#[cfg(any(feature = "screenshot", feature = "perf"))]
mod preview;
mod prism;
mod review;
mod sync_panel;
#[cfg(test)]
mod tests;

use cards::OpenMods;
use cloud::CloudPack;
use details::SharedPack;
use install::Installer;
use list::ModpackList;
use op::{Op, Outcome};

/// A modpack of the list.
type Pack = Modpack<Arc<LocalModpack>, CloudPack>;

/// What the page shows: the list, or one modpack's mods.
enum View {
    List,
    /// A local pack's Details.
    Details {
        view: Entity<ModpackView>,
        _events: Subscription,
    },
    /// A Quadrant Share or Quadrant Sync pack, with its download.
    Shared(Box<SharedPack>),
}

pub struct ModpacksPage {
    list: Entity<ModpackList>,
    installer: Entity<Installer>,
    view: View,
    /// The view the last change of view left, fading out under the new one
    /// until the crossfade ends, and the crossfade's number.
    leaving: Option<(View, usize)>,
    leaving_done: Task<()>,
    /// Held while the page is shown.
    watch: Option<Watch>,
    /// A sync the cloud refused for being older, waiting for the dialog.
    sync_conflict: Option<Arc<LocalModpack>>,
    /// The open shared pack's read of the account's own uploads.
    trusting: Task<()>,
    /// A shared pack's cards' `Mod.tsx` entrance, and where it puts them
    /// this frame.
    shared_entrance: motion::CardEntrance,
    shared_frame: Option<(Pixels, f32)>,
}

impl ModpacksPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A shared pack's cards fill in as their providers answer.
        let catalog = ModCatalog::global(cx);
        cx.observe(&catalog, |this, _, cx| {
            if let View::Shared(shared) = &mut this.view {
                shared.retally(cx);
                cx.notify();
            }
        })
        .detach();
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, Self::op_ended).detach();
        let installer = cx.new(Installer::new);
        let list = cx.new(|cx| ModpackList::new(installer.clone(), window, cx));
        cx.subscribe(&list, |this, _, open: &OpenMods, cx| match open {
            OpenMods::Local(modpack) => this.open_details(modpack.clone(), cx),
            OpenMods::Cloud(modpack, link) => {
                let shared = SharedPack::new((**modpack).clone(), Some(link.clone()));
                this.show(View::Shared(Box::new(shared)), cx);
            }
        })
        .detach();
        Self {
            list,
            installer,
            view: View::List,
            leaving: None,
            leaving_done: Task::ready(()),
            watch: Some(LocalPacks::watch(cx)),
            sync_conflict: None,
            trusting: Task::ready(()),
            shared_entrance: motion::CardEntrance::Rest,
            shared_frame: None,
        }
    }

    /// Reads what no store keeps current again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.watch = Some(LocalPacks::watch(cx));
        self.list.update(cx, |list, cx| list.revalidate(cx));
    }

    /// Once the page is hidden the folders needn't be watched for it, and an
    /// open pack's upload panel closes.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.watch = None;
        self.installer
            .update(cx, |installer, _| installer.drop_questions());
        if let View::Details { view, .. } = &self.view {
            view.update(cx, |view, cx| view.close_uploads(cx));
        }
    }

    /// Does what only the page can once an op ended, which has said so itself.
    fn op_ended(&mut self, _: Entity<InFlight<Op>>, ended: &Ended<Op>, cx: &mut Context<Self>) {
        match (&ended.op, &ended.result) {
            (_, Ok(Outcome::Shared { modpack, code })) => {
                let shared = SharedPack::from_share((**modpack).clone(), code.clone());
                self.show(View::Shared(Box::new(shared)), cx);
            }
            (Op::Sync { modpack, .. }, Ok(Outcome::OlderThanCloud)) => {
                self.sync_conflict = Some(modpack.clone());
                cx.notify();
            }
            _ => {}
        }
    }

    /// Looks a share code up and shows its pack, as a Quadrant Share link
    /// does.
    pub fn import_share(&mut self, code: String, cx: &mut Context<Self>) {
        InFlight::start(Op::ResolveShare(code), cx);
    }

    fn show(&mut self, mut view: View, cx: &mut Context<Self>) {
        self.trusting = Task::ready(());
        self.installer
            .update(cx, |installer, _| installer.drop_questions());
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
            View::List => self
                .list
                .update(cx, |list, cx| list.focus_search(window, cx)),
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

    /// The desktop app's question when the cloud copy is newer than this one.
    pub fn confirm_sync_anyway(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = t_with("cloudSyncNewerQuestionText", &[("name", &modpack.name)]);
        Ask::new(t("cloudSyncNewerQuestion"), t("syncAnyway")).open(
            dialog::text(text),
            move |_, cx| {
                let op = Op::Sync {
                    modpack,
                    overwrite: true,
                };
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    }

    fn render_view(&self, view: &View, leaving: bool, cx: &mut Context<Self>) -> AnyElement {
        match view {
            View::List => self.list.clone().into_any_element(),
            View::Details { view, .. } => view.clone().into_any_element(),
            View::Shared(shared) => self.render_shared(shared, leaving, cx),
        }
    }
}

/// The desktop app's `.input`: an `h-10` slate-700 pill.
fn pill<E: Styled>(control: E) -> E {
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
