//! What to do about a Java that the user chose and that can't run the game.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    launcher::{java::WrongJava, options::InstanceOptions},
    models::JavaChoice,
};
use quadrant_host::launcher::PlayOptions;

use super::Game;
use crate::{
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_with},
    instances::{Change, Group, Op, Outcome},
    ops::InFlight,
    theme::Tone,
    widgets,
};

/// Asks whether the instance of `game` should have the right Java from now on, or be
/// played with this one all the same.
pub(super) fn ask(
    wrong: WrongJava,
    game: Game,
    how: PlayOptions,
    window: &mut Window,
    cx: &mut App,
) {
    let chosen = wrong.chosen.to_string();
    let values = [
        ("java", chosen.as_str()),
        ("version", &wrong.minecraft_version),
    ];
    let title = t_with("wrongJavaTitle", &values);
    let text = text(&wrong);
    // Whether not to ask about it again.
    let remembers = Rc::new(Cell::new(false));
    let body = {
        let (game, how) = (game.clone(), how.clone());
        move |_: &mut Window, _: &mut App| {
            let ticked = remembers.clone();
            let switch = widgets::setting_switch("remember-java", remembers.get())
                .debug_selector(|| "remember-java".into())
                .on_click(move |_, window, _| {
                    ticked.set(!ticked.get());
                    window.refresh();
                });
            let (game, how, wrong) = (game.clone(), how.clone(), wrong.clone());
            let remembers = remembers.clone();
            let anyway = widgets::block_button("any-java", Tone::Control, t("playAnyway"))
                .w_auto()
                .px_4()
                .min_h_10()
                .debug_selector(|| "any-java".into())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    if remembers.get() {
                        let (id, wrong) = (game.id.clone(), wrong.clone());
                        Backend::global(cx).run_logged(cx, "keep a Java", |host| async move {
                            host.launcher().accept_java(&id, wrong)
                        });
                    }
                    let how = PlayOptions {
                        any_java: true,
                        ..how.clone()
                    };
                    game.again(how, window, cx);
                });
            v_flex().gap_4().child(text.clone()).child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .child(anyway)
                    .child(switch)
                    .child(div().min_w_0().child(t("wrongJavaRemember"))),
            )
        }
    };
    let take_right = move |window: &mut Window, cx: &mut App| take_right(game, how, window, cx);
    Ask::new(title, t("useRightJava"))
        .of_launcher()
        .open(body, take_right, window, cx);
}

fn text(wrong: &WrongJava) -> SharedString {
    let key = match wrong.needed {
        // What was made for it breaks on every later one.
        8 => "wrongJavaTextExact",
        _ => "wrongJavaText",
    };
    let (needed, chosen) = (wrong.needed.to_string(), wrong.chosen.to_string());
    t_with(key, &[("needed", &needed), ("java", &chosen)])
}

/// The one that fits is of whose Java the instance has now.
fn take_right(game: Game, how: PlayOptions, window: &mut Window, cx: &mut App) {
    let of = game.id.clone();
    let vendor = Backend::global(cx).run(cx, move |host| async move {
        let defaults = InstanceOptions::defaults(&host.config_values()?);
        let own = host.launcher().get(&of)?.instance.options;
        Ok(own.or(&defaults).java.and_then(|java| java.vendor()))
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let vendor = vendor.await.unwrap_or_default();
        cx.update(|cx| {
            let options = InstanceOptions {
                java: Some(JavaChoice::Automatic { vendor }),
                ..Default::default()
            };
            let op = Op::Edit {
                id: game.id.clone(),
                change: Change::Options(Group::Java, Box::new(options)),
            };
            let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
                if result.is_ok() {
                    let _ = handle.update(cx, |_, window, cx| game.again(how, window, cx));
                }
            };
            InFlight::start_then(op, then, cx);
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::{Empty, Modifiers, TestAppContext, VisualTestContext};
    use quadrant_core::{launcher::instance::NewInstance, models::JavaVendor};

    use super::*;
    use crate::test_app;

    fn wrong() -> WrongJava {
        WrongJava {
            minecraft_version: "1.21.1".to_string(),
            needed: 21,
            chosen: 17,
        }
    }

    /// The dialog for an instance that has a Java of its own.
    fn asked(dir: &std::path::Path, cx: &mut TestAppContext) -> (String, VisualTestContext) {
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir, cx, |_, _| Empty);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let new = NewInstance {
            name: "Isles".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions {
                java: Some(JavaChoice::Managed {
                    vendor: JavaVendor::Zulu,
                    major: 17,
                    version: None,
                }),
                ..Default::default()
            },
        };
        let id = host.launcher().create(new).unwrap().id().to_string();
        let shown = id.clone();
        cx.update(|window, cx| {
            window.activate_window();
            ask(
                wrong(),
                Game::of_instance(shown),
                PlayOptions::default(),
                window,
                cx,
            );
        });
        cx.run_until_parked();
        (id, cx)
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_right_java_is_kept(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (id, mut cx) = asked(dir.path(), cx);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        click("confirm", &mut cx);
        test_app::wait_for(&mut cx, "the right Java", |_| {
            let instance = host.launcher().get(&id).unwrap().instance;
            let vendor = Some(JavaVendor::Zulu);
            instance.options.java == Some(JavaChoice::Automatic { vendor })
        });
    }

    #[gpui::test]
    fn playing_anyway_is_remembered_when_asked_to(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (id, mut cx) = asked(dir.path(), cx);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        click("remember-java", &mut cx);
        click("any-java", &mut cx);
        test_app::wait_for(&mut cx, "the choice to be kept", |_| {
            let instance = host.launcher().get(&id).unwrap().instance;
            instance.accepted_java == Some(wrong())
        });
    }
}
