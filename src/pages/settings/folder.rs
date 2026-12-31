//! The part of the Settings page about the folder that the games are in
//! (feature `launcher`), and moving them.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicU8, Ordering},
};

use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    Render, SharedString, Styled as _, Task, Window, div, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    launcher::instance::{MovePlan, Moved, Usage},
    models::Transfer,
};

use super::{hint, setting};
use crate::{
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    instances::Instances,
    pages::{dialog_choice, installed_content::format_size},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

struct Place {
    folder: PathBuf,
    is_default: bool,
}

/// What goes on with the folder.
enum Doing {
    Nothing,
    /// A dialog is open for another folder, or that is being looked at.
    Choosing,
    Moving {
        percent: i32,
        /// Dropping it stops a copy, which takes a moment.
        follows: Option<Task<()>>,
    },
}

pub struct Folder {
    place: Option<Place>,
    /// Read after the place, since it takes longer.
    usage: Option<Usage>,
    reading: Task<()>,
    doing: Doing,
    /// Where the last move left the old copies.
    old: Option<PathBuf>,
}

impl Folder {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            place: None,
            usage: None,
            reading: Task::ready(()),
            doing: Doing::Nothing,
            old: None,
        };
        this.reload(cx);
        this
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !crate::launcher::is_shown(cx) || matches!(self.doing, Doing::Moving { .. }) {
            return;
        }
        let place = Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            let folder = launcher.instances_folder()?;
            let is_default = folder == launcher.default_instances_folder();
            Ok(Place { folder, is_default })
        });
        let usage =
            Backend::global(cx).run(
                cx,
                |host| async move { host.launcher().instances_usage().await },
            );
        self.reading = cx.spawn(async move |this, cx| {
            let place = place.await;
            let _ = this.update(cx, |this, cx| {
                match place {
                    Ok(place) => this.place = Some(place),
                    Err(error) => log::warn!("Couldn't tell where the games are: {error:#}"),
                }
                cx.notify();
            });
            // It fails while the folder's drive isn't there.
            let usage = usage.await.ok();
            let _ = this.update(cx, |this, cx| {
                this.usage = usage;
                cx.notify();
            });
        });
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("gamesFolder")),
        });
        self.doing = Doing::Choosing;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Some(paths)) => {
                        if let Some(folder) = paths.into_iter().next() {
                            return this.consider(Some(folder), window, cx);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                this.doing = Doing::Nothing;
                cx.notify();
            });
        })
        .detach();
    }

    /// Looks what moving to `folder`, or to the default one, takes, then asks
    /// for it.
    fn consider(&mut self, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.doing = Doing::Choosing;
        cx.notify();
        let task = Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            let list = launcher.list()?;
            let games = list.instances.len() + list.unreadable.len();
            let default = || launcher.default_instances_folder().to_path_buf();
            let folder = folder.unwrap_or_else(default);
            let plan = launcher.plan_move(folder.clone()).await?;
            Ok((folder, plan, games))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.doing = Doing::Nothing;
                cx.notify();
                match result {
                    Ok((folder, plan, games)) => this.ask(folder, plan, games, window, cx),
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
            });
        })
        .detach();
    }

    fn ask(
        &mut self,
        folder: PathBuf,
        plan: MovePlan,
        games: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let title = t_with("moveGamesTitle", &[("folder", &plan.to.to_string_lossy())]);
        let (fits, text) = (plan.fits(), question(&plan, games));
        let confirm = move |id, window: &mut Window, cx: &mut gpui::App| {
            window.close_dialog_by_id(id, cx);
            let _ = this.update(cx, |this, cx| this.start(folder.clone(), cx));
        };
        let body = move |_: &mut Window, _: &mut gpui::App| {
            v_flex()
                .debug_selector(|| "move-games".into())
                .gap_4()
                .children(text.clone())
        };
        let ready = move |_: &gpui::App| if fits { Ready::Yes } else { Ready::No };
        Ask::new(title, t("moveGames"))
            .of_launcher()
            .open_form(body, ready, confirm, window, cx);
    }

    fn start(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let (sender, mut copied) = mpsc::unbounded();
        let last = AtomicU8::new(0);
        let report = move |transfer: Transfer| {
            let percent = transfer.progress().percent();
            if last.swap(percent, Ordering::Relaxed) != percent {
                let _ = sender.unbounded_send(percent);
            }
            // Nobody follows it any more once the user has stopped it.
            !sender.is_closed()
        };
        let follows = cx.spawn(async move |this, cx| {
            while let Some(copied) = copied.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Doing::Moving { percent, .. } = &mut this.doing {
                        *percent = copied.into();
                    }
                    cx.notify();
                });
            }
        });
        self.doing = Doing::Moving {
            percent: 0,
            follows: Some(follows),
        };
        self.old = None;
        cx.notify();
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().move_instances(folder, report).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(Instances::changed);
            let _ = this.update(cx, |this, cx| {
                this.doing = Doing::Nothing;
                match result {
                    Ok(Some(Moved { to, old })) => {
                        let text = t_with("gamesMoved", &[("folder", &to.to_string_lossy())]);
                        snackbar::show(cx, SnackbarKind::Success, text);
                        this.old = old;
                    }
                    Ok(None) => {}
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                this.reload(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Doing::Moving { follows, .. } = &mut self.doing {
            *follows = None;
        }
        cx.notify();
    }

    fn render_place(&self, place: &Place, cx: &mut Context<Self>) -> Div {
        let folder = place.folder.to_string_lossy().into_owned();
        let usage = self.usage.map(|usage| match usage.free {
            Some(free) => t_with(
                "gamesFolderRoom",
                &[
                    ("size", &format_size(usage.bytes)),
                    ("free", &format_size(free)),
                ],
            ),
            None => format_size(usage.bytes).into(),
        });
        let is_choosing = matches!(self.doing, Doing::Choosing);
        let change =
            widgets::pill_button("change-games-folder", Tone::Control, t("browse"), None, cx)
                .debug_selector(|| "change-games-folder".into())
                .loading(is_choosing)
                .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx)));
        let reset = (!place.is_default && !is_choosing).then(|| {
            widgets::pill_button(
                "reset-games-folder",
                Tone::Control,
                t("resetPrismLauncherFolder"),
                None,
                cx,
            )
            .debug_selector(|| "reset-games-folder".into())
            .on_click(cx.listener(|this, _, window, cx| this.consider(None, window, cx)))
        });
        h_flex()
            .flex_wrap()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .flex_basis(rems(15.))
                    .min_w_0()
                    .child(folder)
                    .children(usage.map(hint)),
            )
            .child(change)
            .children(reset)
    }

    fn render_move(&self, percent: i32, is_stopping: bool, cx: &mut Context<Self>) -> Div {
        let stop = widgets::pill_button("stop-moving", Tone::Control, t("cancel"), None, cx)
            .debug_selector(|| "stop-moving".into())
            .loading(is_stopping)
            .on_click(cx.listener(|this, _, _, cx| this.stop(cx)));
        v_flex()
            .gap_4()
            .child(t("movingGames"))
            .child(widgets::progress_bar("moving-games", percent))
            .child(div().flex().child(stop))
    }
}

/// What the dialog says about `plan`.
fn question(plan: &MovePlan, games: usize) -> Vec<SharedString> {
    let size = format_size(plan.bytes);
    let mut text = vec![t_count("moveGamesCount", games, &[("size", &size)])];
    if !plan.fits() {
        let free = format_size(plan.free.unwrap_or_default());
        text.push(t_with("moveGamesNoRoom", &[("free", &free)]));
    } else if !plan.is_same_drive {
        text.push(t("moveGamesCopies"));
    }
    text
}

impl Render for Folder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = match (&self.doing, &self.place) {
            (Doing::Moving { percent, follows }, _) => {
                self.render_move(*percent, follows.is_none(), cx)
            }
            (_, Some(place)) => self.render_place(place, cx),
            (_, None) => div(),
        };
        let old = self
            .old
            .as_ref()
            .map(|old| hint(t_with("oldGames", &[("folder", &old.to_string_lossy())])));
        let field = field
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface);
        let field = v_flex().gap_2().child(field).children(old);
        div()
            .debug_selector(|| "games-folder".into())
            .child(setting(t("gamesFolder"), field))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

    use super::*;
    use crate::test_app;

    /// The part of the page, and an instance.
    fn open(
        dir: &std::path::Path,
        cx: &mut TestAppContext,
    ) -> (Entity<Folder>, String, VisualTestContext) {
        let (folder, mut cx) =
            test_app::open_showing(&["launcher"], dir, cx, |_, cx| Folder::new(cx));
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let new = NewInstance {
            name: "Isles".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions::default(),
        };
        let instance = host.launcher().create(new).unwrap();
        test_app::wait_for(&mut cx, "the folder", |cx| {
            folder.read_with(cx, |folder, _| folder.usage.is_some())
        });
        (folder, instance.id().to_string(), cx)
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn asked(cx: &mut VisualTestContext) {
        test_app::wait_for(cx, "the question", |cx| {
            cx.run_until_parked();
            cx.debug_bounds("move-games").is_some()
        });
    }

    #[gpui::test]
    fn the_games_move_once_the_user_agrees_and_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (folder, id, mut cx) = open(dir.path(), cx);
        let launcher = cx.update(|_, cx| Backend::global(cx).host().launcher().clone());
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        assert!(cx.debug_bounds("reset-games-folder").is_none());

        folder.update_in(&mut cx, |folder, window, cx| {
            folder.consider(Some(elsewhere.clone()), window, cx)
        });
        asked(&mut cx);
        assert_ne!(launcher.instances_folder().unwrap(), elsewhere);
        click("confirm", &mut cx);
        test_app::wait_for(&mut cx, "the move", |cx| {
            folder.read_with(cx, |folder, _| {
                folder
                    .place
                    .as_ref()
                    .is_some_and(|place| place.folder == elsewhere)
            })
        });
        assert_eq!(launcher.list().unwrap().instances[0].instance.id(), id);
        cx.run_until_parked();

        click("reset-games-folder", &mut cx);
        asked(&mut cx);
        click("confirm", &mut cx);
        test_app::wait_for(&mut cx, "the way back", |cx| {
            folder.read_with(cx, |folder, _| {
                folder.place.as_ref().is_some_and(|place| place.is_default)
            })
        });
        assert_eq!(launcher.list().unwrap().instances[0].instance.id(), id);
    }

    #[test]
    fn the_question_says_what_happens() {
        let plan = |is_same_drive, free| MovePlan {
            from: "/a".into(),
            to: "/b".into(),
            bytes: 14 << 30,
            is_same_drive,
            free,
        };
        assert_eq!(question(&plan(true, Some(0)), 4).len(), 1, "it is renamed");
        let copies = question(&plan(false, Some(212 << 30)), 4);
        assert_eq!(copies[1], t("moveGamesCopies"));
        let full = question(&plan(false, Some(1 << 30)), 4);
        assert!(full[1].contains(&format_size(1 << 30)), "{full:?}");
    }
}
