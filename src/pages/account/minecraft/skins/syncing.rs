//! Keeping skins with the Quadrant ID, as the page shows it: which ones and how
//! many it keeps, and the button for the skin that is looked at. The page syncs
//! each time it is shown, and the library is there without waiting for that.

use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, div, rems,
};
use gpui_component::h_flex;
use quadrant_core::account::minecraft::skins::Skin;

use super::{
    SkinsPage,
    op::{self, NotSynced, Op, Synced},
};
use crate::{
    i18n::{t, t_count, t_with},
    loadable::Loadable,
    ops::{self, op_button},
    pages::muted,
    theme::Tone,
    widgets,
};

/// What the last sync found out.
pub(super) enum Cloud {
    /// None has reached the server yet.
    Unknown,
    /// The server is from before synced skins, so nothing about them shows.
    Unavailable,
    /// How many skins the account keeps, and how many it may.
    Keeps { count: usize, limit: usize },
}

impl SkinsPage {
    /// Reads the library again and syncs it, as the page is shown again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list(cx);
        op::sync(cx);
    }

    pub(super) fn synced(
        &mut self,
        op: &Op,
        synced: &Result<Synced, NotSynced>,
        cx: &mut Context<Self>,
    ) {
        match synced {
            Ok(synced) => {
                let &Synced { count, limit, .. } = synced;
                self.cloud = Cloud::Keeps { count, limit };
                self.sync_failed = synced.failed.clone();
                if let Some(file) = op.skin() {
                    self.mark(file, matches!(op, Op::StartSyncing(_)));
                }
            }
            Err(NotSynced::Unavailable) => {
                self.cloud = Cloud::Unavailable;
                self.sync_failed = None;
            }
            // Others were synced elsewhere, and this gets them.
            Err(NotSynced::LimitReached(limit)) => {
                let (count, limit) = (*limit, *limit);
                self.cloud = Cloud::Keeps { count, limit };
                op::sync(cx);
            }
            Err(NotSynced::Failed(why)) if matches!(op, Op::Sync) => {
                self.sync_failed = Some(why.clone());
            }
            // It was told as it ended.
            Err(NotSynced::Failed(_)) => {}
        }
    }

    /// Shows what became of the skin in `file` before the library is read again.
    fn mark(&mut self, file: &str, is_synced: bool) {
        let library = match &mut self.library {
            Loadable::Ready(library) => library.as_mut_slice(),
            _ => &mut [],
        };
        let library = library.iter_mut().map(|kept| &mut kept.skin);
        let shown = self.figures.as_mut().map(|figures| &mut figures.skin);
        for skin in library.chain(shown).filter(|skin| skin.file == file) {
            skin.is_synced = is_synced;
        }
    }

    pub(super) fn is_synced(&self, skin: &Skin) -> bool {
        skin.is_synced && !matches!(self.cloud, Cloud::Unavailable)
    }

    /// "2 of 5 synced".
    pub(super) fn render_count(&self) -> Option<Div> {
        let Cloud::Keeps { count, limit } = self.cloud else {
            return None;
        };
        let (count, limit) = (count.to_string(), limit.to_string());
        let count = t_with("skinsSynced", &[("count", &count), ("limit", &limit)]);
        Some(muted(count).debug_selector(|| "skins-synced".into()))
    }

    /// Why the last sync wasn't finished, until one is.
    pub(super) fn render_sync_failed(&self, cx: &mut Context<Self>) -> Option<Div> {
        let why = self.sync_failed.as_ref()?;
        let again =
            widgets::small_pill_button("skins-sync-again", Tone::Control, t("tryAgain"), None, cx)
                .debug_selector(|| "skins-sync-again".into());
        let why = muted(t_with("skinsSyncFailed", &[("error", why)]));
        Some(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_2()
                .px_1()
                .child(div().flex_1().min_w(rems(12.)).child(why))
                .child(op_button(again, Op::Sync, ops::start, cx)),
        )
    }

    /// What can be done about `skin`, once it is known whether anything can.
    pub(super) fn render_syncing(&self, skin: &Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Cloud::Keeps { count, limit } = self.cloud else {
            return None;
        };
        let file = skin.file.clone();
        let button = |id: &'static str, label, hint, cx: &App| {
            widgets::small_pill_button(id, Tone::Control, t(label), None, cx)
                .debug_selector(move || id.into())
                .tooltip(t(hint))
        };
        Some(if skin.is_synced {
            let (label, hint) = ("skinStopSyncing", "skinStopSyncingHint");
            let stop = button("skin-stop-syncing", label, hint, cx);
            op_button(stop, Op::StopSyncing(file), ops::start, cx).into_any_element()
        } else if count >= limit {
            muted(t_count("errorSkinLimitReached", limit, &[]))
                .debug_selector(|| "skin-sync-full".into())
                .text_center()
                .into_any_element()
        } else {
            let start = button("skin-sync", "skinSync", "skinSyncHint", cx);
            op_button(start, Op::StartSyncing(file), ops::start, cx).into_any_element()
        })
    }
}
