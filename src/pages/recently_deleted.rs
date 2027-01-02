//! What was recently deleted, in a dialog to put it back from, and the Undo that
//! a snackbar has right after something is.

use gpui::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, rems, uniform_list,
};
use gpui_component::{Icon, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::recently_deleted::{DeletedItem, DeletedKind};
use quadrant_host::QuadrantHost;

use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    i18n::{describe, t, t_count, t_with},
    loadable::{Loadable, Reload},
    local_packs::LocalPacks,
    ops::{self, Ended, InFlight, op_button},
    pages::{installed_content::format_size, pack_ui::muted},
    snackbar::{self, Action, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Round},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Restore(Vec<DeletedItem>),
    DeleteForGood(DeletedItem),
}

impl Op {
    fn items(&self) -> &[DeletedItem] {
        match self {
            Self::Restore(items) => items,
            Self::DeleteForGood(item) => std::slice::from_ref(item),
        }
    }
}

/// What came of putting things back. One that can't be keeps none of the others
/// away, and stays in the list.
#[derive(Default)]
pub struct Restored {
    /// The names of what is back, which may have got a number.
    names: Vec<String>,
    failed: Vec<String>,
    /// Why the first of them failed.
    why: SharedString,
    /// The games that can't have a modpack again now.
    without: Vec<String>,
    /// Why the first of them can't.
    why_without: SharedString,
}

impl Restored {
    fn told(&self) -> (SnackbarKind, SharedString) {
        let back = match &self.names[..] {
            [] => None,
            [name] => Some(t_with("restored", &[("name", name)])),
            names => Some(t_count("restoredCount", names.len(), &[])),
        };
        let back = match &self.without[..] {
            [] => back,
            games => {
                let values = [
                    ("names", &games.join(", ")[..]),
                    ("error", &self.why_without),
                ];
                let without = t_with("restoredWithout", &values);
                back.map(|back| format!("{back}. {without}").into())
            }
        };
        if self.failed.is_empty() {
            let kind = match self.without.is_empty() {
                true => SnackbarKind::Success,
                false => SnackbarKind::Warning,
            };
            return (kind, back.unwrap_or_default());
        }
        let names = self.failed.join(", ");
        let failed = t_with("notRestored", &[("names", &names), ("error", &self.why)]);
        let back = back.map(|back| format!("{back}. {failed}"));
        (SnackbarKind::Error, back.map_or(failed, Into::into))
    }
}

impl ops::Op for Op {
    type Done = Restored;

    fn waits_for(&self, running: &Self) -> bool {
        let theirs = running.items();
        let mut ours = self.items().iter();
        ours.any(|item| theirs.iter().any(|other| other.id == item.id))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Restored> {
        match self {
            Self::Restore(items) => {
                let mut done = Restored::default();
                for item in items {
                    let is_instance = item.kind == DeletedKind::Instance;
                    match host.restore_deleted(&item.id).await {
                        // An instance comes back under its id.
                        Ok(_) if is_instance => done.names.push(item.name),
                        Ok(back) => {
                            // An instance that waits gets it as the modpack is played,
                            // which is how it is played here.
                            done.names.push(back.name);
                            for (game, error) in back.without {
                                if done.without.is_empty() {
                                    done.why_without = describe(error);
                                }
                                // The Minecraft folder has no name.
                                let game = match game.is_empty() {
                                    true => t("installedContentMinecraft").to_string(),
                                    false => game,
                                };
                                done.without.push(game);
                            }
                        }
                        Err(error) => {
                            log::warn!("Couldn't restore {}: {error:#}", item.name);
                            if done.failed.is_empty() {
                                done.why = describe(error);
                            }
                            done.failed.push(item.name);
                        }
                    }
                }
                Ok(done)
            }
            Self::DeleteForGood(item) => {
                host.delete_for_good(&item.id).await?;
                Ok(Restored::default())
            }
        }
    }

    fn ended(&self, result: &Result<Restored, SharedString>, cx: &mut App) {
        if let Self::Restore(_) = self {
            LocalPacks::changed(cx);
            #[cfg(feature = "launcher")]
            crate::instances::Instances::changed(cx);
        }
        match (self, result) {
            (_, Err(error)) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            (Self::Restore(_), Ok(restored)) => {
                let (kind, text) = restored.told();
                snackbar::show(cx, kind, text);
            }
            // The list shows it.
            (Self::DeleteForGood(_), Ok(_)) => {}
        }
    }
}

/// Says that `items` were deleted, as `text` does, with the ways back.
pub fn offer_undo(text: SharedString, items: Vec<DeletedItem>, cx: &mut App) {
    let undo = Action::new("undo", move |_, cx| {
        InFlight::start(Op::Restore(items.clone()), cx);
    });
    let all = Action::new("recentlyDeleted", open);
    snackbar::offer(cx, SnackbarKind::Deleted, text, vec![undo, all]);
}

/// Opens the list over whatever page is shown.
pub fn open(window: &mut Window, cx: &mut App) {
    let list = cx.new(RecentlyDeleted::new);
    Ask::show(t("recentlyDeleted"), move |_, _| list.clone(), window, cx);
}

/// The height of a row with the gap after it, in rems.
const ROW: f32 = 5.75;

struct RecentlyDeleted {
    items: Loadable<Vec<DeletedItem>>,
    listing: Reload,
    scroll: UniformListScrollHandle,
}

impl RecentlyDeleted {
    fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, _: &Ended<Op>, cx| this.load(cx))
            .detach();
        let mut list = Self {
            items: Loadable::Idle,
            listing: Reload::default(),
            scroll: UniformListScrollHandle::new(),
        };
        list.load(cx);
        list
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.items.reload();
        let task = Backend::global(cx).run(cx, |host| async move { host.recently_deleted().await });
        self.listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.items = Loadable::from_result(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask_for_good(&mut self, op: Op, window: &mut Window, cx: &mut Context<Self>) {
        let [item] = op.items() else { return };
        let text = match item.kind {
            DeletedKind::Instance => t("deleteForGoodInstanceText"),
            _ => t("deleteForGoodText"),
        };
        let title = t_with("deleteForGoodTitle", &[("name", &item.name)]);
        Ask::destructive(title, t("deleteForGood")).open(
            dialog::text(text),
            move |_, cx| {
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Loadable::Ready(items) = &self.items else {
            return div().into_any_element();
        };
        let item = &items[index];
        let p = theme::palette();
        let (icon, kind) = look(item.kind);
        let what = [Some(t(kind)), item.from.clone().map(SharedString::from)];
        let what: Vec<_> = what.into_iter().flatten().collect();
        let days = (chrono::Utc::now() - item.deleted).num_days();
        let days = usize::try_from(days).unwrap_or_default();
        let when = match days {
            0 => t("deletedToday"),
            days => t_count("deletedDaysAgo", days, &[]),
        };
        let restoring = Op::Restore(vec![item.clone()]);
        let waits = InFlight::<Op>::global(cx).read(cx).waits(&restoring);
        let label = t_with("restoreLabel", &[("name", &item.name)]);
        let restore =
            widgets::small_pill_button(("restore", index), Tone::Neutral, t("restore"), None, cx)
                .debug_selector(|| format!("restore-{}", item.name))
                .accessibility_label(label);
        let label = t_with("deleteForGoodTitle", &[("name", &item.name)]);
        let for_good = widgets::round_button(
            ("for-good", index),
            Tone::Destructive,
            MdIcon::Delete,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| format!("for-good-{}", item.name))
        .tooltip(t("deleteForGood"))
        .accessibility_label(label);
        let restore = op_button(restore, restoring, ops::start, cx);
        let for_good = op_button(
            for_good,
            Op::DeleteForGood(item.clone()),
            Self::ask_for_good,
            cx,
        );
        let disabled = || widgets::disabled_when(waits);
        let row = h_flex()
            .size_full()
            .px_3()
            .gap_3()
            .rounded(theme::radius_tile())
            .map(theme::card)
            .child(
                h_flex()
                    .flex_none()
                    .size_11()
                    .justify_center()
                    .rounded(theme::radius_tile())
                    .bg(p.control)
                    .child(Icon::new(icon).size_5()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(item.name.clone()),
                    )
                    .children(
                        [
                            what.join(" · "),
                            format!("{when} · {}", format_size(item.size)),
                        ]
                        .map(|line| muted(line).text_xs().truncate()),
                    ),
            )
            .child(disabled()(restore))
            .child(disabled()(for_good));
        div().h(rems(ROW)).pb_2().child(row).into_any_element()
    }
}

/// How a kind of thing is drawn, and what the locales call it.
fn look(kind: DeletedKind) -> (MdIcon, &'static str) {
    match kind {
        DeletedKind::Instance => (MdIcon::Computer, "deletedInstance"),
        DeletedKind::Modpack => (MdIcon::Extension, "deletedModpack"),
        DeletedKind::World => (MdIcon::Public, "deletedWorld"),
        DeletedKind::Screenshot => (MdIcon::Image, "deletedScreenshot"),
        DeletedKind::ResourcePack => (MdIcon::GridView, "packKindResourcePack"),
        DeletedKind::ShaderPack => (MdIcon::WbSunny, "packKindShader"),
        DeletedKind::DataPack => (MdIcon::Archive, "deletedDataPack"),
        DeletedKind::Unknown => (MdIcon::Description, "deletedUnknown"),
    }
}

impl Render for RecentlyDeleted {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centered = |child: AnyElement| h_flex().p_8().justify_center().child(child);
        let content = match &self.items {
            Loadable::Idle | Loadable::Loading => {
                centered(widgets::circular_progress("deleted-progress").into_any_element())
            }
            Loadable::Failed(error) => centered(
                widgets::failed_state(error)
                    .child(
                        widgets::try_again("retry", cx)
                            .mt_4()
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .into_any_element(),
            ),
            Loadable::Ready(items) if items.is_empty() => centered(
                div()
                    .debug_selector(|| "nothing-deleted".into())
                    .text_color(theme::palette().text_muted)
                    .child(t("recentlyDeletedEmpty"))
                    .into_any_element(),
            ),
            Loadable::Ready(items) => {
                let count = items.len();
                let rem = window.rem_size();
                // What the dialog has around the list, and the window's edges.
                let room = (window.viewport_size().height - rems(18.) * rem).max(rems(ROW) * rem);
                let height = (rems(ROW * count as f32) * rem)
                    .min(room)
                    .min(rems(26.) * rem);
                let rows = uniform_list(
                    "deleted",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        range.map(|index| this.render_row(index, cx)).collect()
                    }),
                );
                div()
                    .relative()
                    .h(height)
                    .child(rows.size_full().track_scroll(&self.scroll))
                    .vertical_scrollbar(&self.scroll)
            }
        };
        v_flex()
            .gap_4()
            .child(muted(t("recentlyDeletedHint")))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_back_is_said_beside_what_is_not() {
        let told = |names: &[&str], failed: &[&str]| {
            let owned = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
            let restored = Restored {
                names: owned(names),
                failed: owned(failed),
                why: "No.".into(),
                ..Restored::default()
            };
            restored.told().1.to_string()
        };
        assert_eq!(told(&["a", "b"], &[]), "2 things are back");
        assert_eq!(
            told(&["a"], &["b"]),
            "a is back. Couldn't bring back b. No."
        );
        assert_eq!(told(&[], &["b", "c"]), "Couldn't bring back b, c. No.");

        let (kind, text) = Restored {
            names: vec!["Pack".into()],
            without: vec!["Survival".into()],
            why_without: "It runs.".into(),
            ..Restored::default()
        }
        .told();
        assert_eq!(kind, SnackbarKind::Warning);
        assert_eq!(text, "Pack is back. Still without it: Survival. It runs.");
    }
}
