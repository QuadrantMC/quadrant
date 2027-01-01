//! What was changed in a modpack, in a dialog to go back from, and the Undo that
//! a snackbar has right after a change.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    models::{InstalledMod, NO_VERSION},
    modpacks::{diff::PackDiff, history::PastChange},
    on_off::file_of,
    pack_dir::history::Reason,
};
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    dialog::{self, Ask},
    i18n::{t, t_count, t_with},
    installs::{ModOp, UndoInstall},
    loadable::{Loadable, Reload},
    local_packs::LocalPacks,
    ops::{self, Ended, InFlight, op_button},
    pages::{
        entry_tabs::{
            dates,
            mods::{PackOp, text::versions},
        },
        is_installing,
        mod_uploads::FileOp,
        modpacks,
        pack_ui::muted,
    },
    snackbar::{self, Action, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// Makes a modpack again what it was before one of its changes.
#[derive(Clone, Debug, PartialEq)]
pub struct TakeBack {
    modpack: String,
    point: u32,
    /// Whether it is the Undo of that change, which takes no other one back.
    is_undo: bool,
}

/// Whether all of the modpack `name` is made what it was.
pub fn is_going_back(name: &str, cx: &App) -> bool {
    InFlight::<TakeBack>::is_any(cx, |op| op.modpack == name)
}

impl ops::Op for TakeBack {
    /// The point that leads forward again, unless there was nothing to do.
    type Done = Option<u32>;

    fn waits_for(&self, running: &Self) -> bool {
        self.modpack == running.modpack
    }

    fn same(&self, running: &Self) -> bool {
        self == running
    }

    fn blocked(&self, cx: &App) -> bool {
        let name = &self.modpack;
        is_installing(name, cx)
            || modpacks::is_moving(name, cx)
            || InFlight::<ModOp>::is_any(cx, |op| op.modpack() == Some(name))
            || InFlight::<UndoInstall>::is_any(cx, |op| op.modpack == *name)
            || InFlight::<PackOp>::is_any(cx, |op| op.modpack == *name)
            || InFlight::<FileOp>::is_any(cx, |op| op.modpack == *name)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Option<u32>> {
        match self.is_undo {
            true => host.undo_change(&self.modpack, self.point).await,
            false => host.go_back(&self.modpack, self.point).await,
        }
    }

    fn ended(&self, result: &Result<Option<u32>, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        let name = &self.modpack;
        match result {
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            Ok(_) if self.is_undo => snackbar::show(cx, SnackbarKind::Success, t("changeUndone")),
            Ok(None) => snackbar::show(cx, SnackbarKind::Success, went_back(name)),
            Ok(Some(forward)) => {
                let undo = undo(name.clone(), *forward);
                snackbar::offer(cx, SnackbarKind::Success, went_back(name), vec![undo]);
            }
        }
    }
}

fn went_back(name: &str) -> SharedString {
    t_with("historyWentBack", &[("name", name)])
}

/// What a snackbar about the last change of a modpack has, which is the one that
/// `point` is from before.
pub fn undo(modpack: String, point: u32) -> Action {
    Action::new("undo", move |_, cx| {
        let op = TakeBack {
            modpack: modpack.clone(),
            point,
            is_undo: true,
        };
        InFlight::start(op, cx);
    })
}

/// Opens the history of the modpack `name` over whatever page is shown.
pub fn open(name: String, window: &mut Window, cx: &mut App) {
    let title = t_with("historyOf", &[("name", &name)]);
    let history = cx.new(|cx| PackHistory::new(name, cx));
    Ask::show(title, move |_, _| history.clone(), window, cx);
}

/// How many lines of what a change did are in the list.
const LINES: usize = 4;

struct PackHistory {
    name: String,
    changes: Loadable<Vec<PastChange>>,
    reading: Reload,
    scroll: ScrollHandle,
}

impl PackHistory {
    fn new(name: String, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<TakeBack>::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, _: &Ended<TakeBack>, cx| {
            this.load(cx)
        })
        .detach();
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |this, _, cx| this.load(cx)).detach();
        let mut history = Self {
            name,
            changes: Loadable::Idle,
            reading: Reload::default(),
            scroll: ScrollHandle::new(),
        };
        history.load(cx);
        history
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.changes.reload();
        let name = self.name.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.modpack_history(&name).await });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.changes = Loadable::from_result(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn ask(&mut self, op: TakeBack, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(changes) = &self.changes else {
            return;
        };
        let Some(change) = changes.iter().find(|change| change.point == op.point) else {
            return;
        };
        ask(op, change, window, cx);
    }

    fn render_change(&self, change: &PastChange, cx: &mut Context<Self>) -> AnyElement {
        let point = change.point;
        let when = when(change);
        let reason = t(words(change.reason));
        let about = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::BOLD)
                    .child(reason.clone()),
            )
            .child(muted(when.clone()).text_xs());
        let op = TakeBack {
            modpack: self.name.clone(),
            point,
            is_undo: false,
        };
        let differs = count(&change.going_back);
        let action = if differs == 0 {
            muted(t("historyAsNow"))
                .debug_selector(move || format!("as-now-{point}"))
                .flex_none()
                .text_xs()
                .into_any_element()
        } else {
            let waits = InFlight::<TakeBack>::global(cx).read(cx).waits(&op);
            let values = [("change", reason.as_ref()), ("date", &when)];
            let button = widgets::small_pill_button(
                ("go-back", point as usize),
                Tone::Neutral,
                t("historyGoBack"),
                None,
                cx,
            )
            .debug_selector(move || format!("go-back-{point}"))
            .accessibility_label(t_with("historyGoBackLabel", &values));
            let button = op_button(button, op, Self::ask, cx);
            widgets::disabled_when(waits)(button).into_any_element()
        };
        let differs = (differs > 0).then(|| {
            let differs = t_count("historyDiffers", differs, &[]);
            muted(differs).text_xs()
        });
        v_flex()
            .debug_selector(move || format!("change-{point}"))
            .p_3()
            .gap_2()
            .rounded(theme::radius_tile())
            .map(theme::card)
            .child(h_flex().items_start().gap_3().child(about).child(action))
            .child(differences(&change.changed, LINES))
            .children(differs)
            .into_any_element()
    }
}

/// Asks before `op` makes the modpack what it was before `change`.
fn ask(op: TakeBack, change: &PastChange, window: &mut Window, cx: &mut App) {
    let title = t_with("historyGoBackTitle", &[("name", &op.modpack)]);
    let diff = change.going_back.clone();
    let scroll = ScrollHandle::new();
    let body = move |window: &mut Window, _: &mut App| {
        let room = dialog::room(window) * 0.7;
        let changes = [differences(&diff, usize::MAX)];
        v_flex()
            .gap_3()
            .child(t("historyGoBackText"))
            .child(dialog::scrolling("going-back", &scroll, room, changes))
            .child(muted(t("historyGoBackHint")))
    };
    let start = move |_: &mut Window, cx: &mut App| {
        InFlight::start(op, cx);
    };
    Ask::new(title, t("historyGoBack")).open(body, start, window, cx);
}

/// What the button of `change` asks.
#[cfg(feature = "screenshot")]
pub fn preview_question(modpack: &str, change: &PastChange, window: &mut Window, cx: &mut App) {
    let op = TakeBack {
        modpack: modpack.into(),
        point: change.point,
        is_undo: false,
    };
    ask(op, change, window, cx);
}

/// What the locales call it.
/// "Yesterday, 11:21"
fn when(change: &PastChange) -> String {
    let day = dates::day(dates::day_of(change.made));
    format!("{day}, {}", dates::time(change.made))
}

/// "Updated · Yesterday, 11:21"
pub fn in_words(change: &PastChange) -> String {
    format!("{} · {}", t(words(change.reason)), when(change))
}

fn words(reason: Reason) -> &'static str {
    match reason {
        Reason::Installed => "historyInstalled",
        Reason::Updated => "historyUpdated",
        Reason::Deleted => "historyDeleted",
        Reason::TurnedOn => "historyTurnedOn",
        Reason::TurnedOff => "historyTurnedOff",
        Reason::Switched => "historySwitched",
        Reason::Edited => "historyEdited",
        Reason::AddedFiles => "historyAddedFiles",
        Reason::Listed => "historyListed",
        Reason::Synced => "historySynced",
        Reason::Replaced => "historyReplaced",
        Reason::Repaired => "historyRepaired",
        Reason::WentBack => "historyReasonWentBack",
        Reason::Unknown => "historyUnknown",
    }
}

fn count(diff: &PackDiff) -> usize {
    usize::from(diff.version.is_some())
        + usize::from(diff.mod_loader.is_some())
        + diff.added.len()
        + diff.removed.len()
        + diff.changed.len()
}

/// A line for each of the differences, and how many more there are than `most`.
fn differences(diff: &PackDiff, most: usize) -> Div {
    let lines = lines_of(diff, most).into_iter();
    v_flex()
        .text_sm()
        .text_color(theme::palette().text_soft)
        .children(lines.map(|line| div().min_w_0().child(line)))
}

fn lines_of(diff: &PackDiff, most: usize) -> Vec<SharedString> {
    let mut lines: Vec<SharedString> = Vec::new();
    if let Some(version) = &diff.version {
        let known = |version: &str| match version {
            "" => NO_VERSION.to_string(),
            version => version.to_string(),
        };
        let (from, to) = (known(&version.from), known(&version.to));
        lines.push(format!("Minecraft {from} → {to}").into());
    }
    if let Some(loader) = &diff.mod_loader {
        lines.push(format!("{} → {}", loader.from, loader.to).into());
    }
    let signed = |sign: char| {
        move |entry: &InstalledMod| SharedString::from(format!("{sign} {}", entry.display_name()))
    };
    lines.extend(diff.added.iter().map(signed('+')));
    lines.extend(diff.removed.iter().map(signed('−')));
    for changed in &diff.changed {
        let name = changed.to.display_name();
        if changed.other_file {
            let file = |entry: &InstalledMod| file_of(entry).map(|file| file.name);
            let (from, to) = match (file(&changed.from), file(&changed.to)) {
                (Some(from), Some(to)) => versions(&from, &to),
                _ => (changed.from.version.clone(), changed.to.version.clone()),
            };
            lines.push(match from == to {
                true => t_with("historyOtherFile", &[("name", name)]),
                false => format!("{name} {from} → {to}").into(),
            });
        }
        if let Some(is_off) = &changed.is_off {
            let key = if is_off.to {
                "historyNowOff"
            } else {
                "historyNowOn"
            };
            lines.push(t_with(key, &[("name", name)]));
        }
    }
    // One more line is no longer than saying so.
    let shown = if lines.len() > most.saturating_add(1) {
        most
    } else {
        lines.len()
    };
    let more = lines.len() - shown;
    lines.truncate(shown);
    if more > 0 {
        lines.push(t_count("andMore", more, &[]));
    }
    lines
}

impl Render for PackHistory {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centered = |child: AnyElement| h_flex().p_8().justify_center().child(child);
        let content = match &self.changes {
            Loadable::Idle | Loadable::Loading => {
                centered(widgets::circular_progress("history-progress").into_any_element())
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
            Loadable::Ready(changes) if changes.is_empty() => centered(
                div()
                    .debug_selector(|| "no-history".into())
                    .text_color(theme::palette().text_muted)
                    .child(t("historyEmpty"))
                    .into_any_element(),
            ),
            Loadable::Ready(changes) => {
                let rows: Vec<_> = changes
                    .iter()
                    .map(|change| div().pb_2().child(self.render_change(change, cx)))
                    .collect();
                // What the dialog has around the list.
                let room = dialog::room(window) * 0.8;
                dialog::scrolling("history", &self.scroll, room, rows)
            }
        };
        v_flex()
            .gap_4()
            .child(muted(t("historyHint")))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{Empty, TestAppContext, VisualTestContext};
    use gpui_component::WindowExt as _;
    use quadrant_core::{
        install::plan::InstallPlan,
        models::{ModLoader, ModSource},
        modpacks::{
            diff::{Changed, ChangedMod},
            items::PackItem,
        },
    };

    use super::*;
    use crate::test_app::{self, click, wait_for};

    const PACK: &str = "Alpha";

    fn entry(id: &str) -> InstalledMod {
        InstalledMod {
            name: id.into(),
            ..InstalledMod::minimal(
                id.into(),
                ModSource::Online,
                format!("https://example.com/{id}.jar"),
            )
        }
    }

    /// Runs `change` on the host and waits for it.
    fn with_host<F: Future<Output = anyhow::Result<()>> + Send + 'static>(
        cx: &mut VisualTestContext,
        change: impl FnOnce(QuadrantHost) -> F + Send + 'static,
    ) {
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let set = done.clone();
        cx.update(|_, cx| {
            let task = Backend::global(cx).run(cx, change);
            cx.spawn(async move |_| {
                task.await.unwrap();
                set.set(true);
            })
            .detach();
        });
        wait_for(cx, "the host", |_| done.get());
    }

    /// A modpack with `a` and `b`, of which `a` was deleted at the point 3 and `b`
    /// turned off at 4.
    fn changed(dir: &Path, cx: &mut TestAppContext) -> VisualTestContext {
        let (_, mut cx) = test_app::open(dir, cx, |_, _| Empty);
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(900.)));
        with_host(&mut cx, |host| async move {
            host.create_modpack(PACK.into(), "1.21.1".into(), ModLoader::Fabric)
                .await?;
            let folder = host.get_modpacks_folder()?.join(PACK);
            for id in ["a", "b"] {
                std::fs::write(folder.join(format!("{id}.jar")), id)?;
                host.register_mod(entry(id), PACK.into()).await?;
            }
            let item = |id: &str| vec![PackItem::of(&entry(id))];
            host.delete_mods(PACK, item("a")).await?;
            host.switch_mods(PACK, item("b"), false).await?;
            Ok(())
        });
        cx
    }

    #[gpui::test]
    fn a_modpack_goes_back_and_undo_leads_forward(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = changed(dir.path(), cx);
        let has = |name: &str| {
            dir.path()
                .join("mc/modpacks")
                .join(PACK)
                .join(name)
                .exists()
        };
        cx.update(|window, cx| open(PACK.into(), window, cx));
        wait_for(&mut cx, "the history", |cx| {
            cx.debug_bounds("change-4").is_some()
        });
        for change in ["change-1", "change-2", "change-3"] {
            assert!(cx.debug_bounds(change).is_some(), "{change}");
        }

        click(&mut cx, "go-back-3");
        click(&mut cx, "cancel");
        assert!(!has("a.jar"));
        click(&mut cx, "go-back-3");
        click(&mut cx, "confirm");
        wait_for(&mut cx, "both mods", |_| has("a.jar") && has("b.jar"));
        // The list stays, with what was done just now and where it is.
        wait_for(&mut cx, "the change", |cx| {
            cx.debug_bounds("change-5").is_some() && cx.debug_bounds("as-now-3").is_some()
        });
        let text = cx.update(|_, cx| snackbar::text(cx));
        assert_eq!(text, Some(went_back(PACK)));

        cx.update(|window, cx| snackbar::press("undo", window, cx));
        wait_for(&mut cx, "what was there", |_| {
            !has("a.jar") && has("b.jar.disabled")
        });
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
    }

    #[gpui::test]
    fn a_modpack_without_changes_says_so(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        with_host(&mut cx, |host| async move {
            host.create_modpack(PACK.into(), "1.21.1".into(), ModLoader::Fabric)
                .await
        });
        cx.update(|window, cx| open(PACK.into(), window, cx));
        wait_for(&mut cx, "the history", |cx| {
            cx.debug_bounds("no-history").is_some()
        });
    }

    #[gpui::test]
    fn nothing_else_changes_a_modpack_that_goes_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.update(|_, cx| {
            let back = |modpack: &str| TakeBack {
                modpack: modpack.into(),
                point: 1,
                is_undo: false,
            };
            let delete = |modpack: &str| modpacks::tests::delete(modpack);
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([back(PACK)], cx));
            assert!(ops::Op::blocked(&delete(PACK), cx) && is_installing(PACK, cx));
            assert!(!ops::Op::blocked(&delete("Beta"), cx));
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([] as [TakeBack; 0], cx));
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([delete(PACK)], cx));
            assert!(ops::Op::blocked(&back(PACK), cx));
            assert!(!ops::Op::blocked(&back("Beta"), cx));
        });
    }

    #[gpui::test]
    fn an_update_of_one_mod_can_be_undone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = changed(dir.path(), cx);
        cx.update(|_, cx| {
            let update = crate::installs::tests::install("b", PACK);
            let plan = InstallPlan {
                point: Some(4),
                ..InstallPlan::default()
            };
            ops::Op::ended(&update, &Ok(Some(plan)), cx);
        });
        cx.update(|window, cx| snackbar::press("undo", window, cx));
        let file = dir.path().join("mc/modpacks").join(PACK).join("b.jar");
        wait_for(&mut cx, "the mod to be on", |_| file.exists());
    }

    #[test]
    fn a_long_change_is_cut_short() {
        let mods = |count: usize| (0..count).map(|it| entry(&it.to_string())).collect();
        let diff = PackDiff {
            added: mods(3),
            removed: mods(2),
            changed: vec![ChangedMod {
                from: entry("a"),
                to: entry("a"),
                other_file: true,
                is_off: Some(Changed {
                    from: false,
                    to: true,
                }),
            }],
            ..PackDiff::default()
        };
        assert_eq!(count(&diff), 6);
        assert_eq!(lines_of(&diff, usize::MAX).len(), 7);
        let short = lines_of(&diff, 4);
        assert_eq!(short[3..], ["− 0", "and 3 more"]);
        assert_eq!(lines_of(&diff, 6).len(), 7);
    }
}
