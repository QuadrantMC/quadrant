//! The introduction on a first start, and the one about friends and how they
//! connect. A data folder that was already in use skips the first. Friends wait
//! until they are shown, also on a computer that already had Quadrant.
//!
//! The slides lie side by side in one strip, which glides to the next inside a
//! card that stays. When friends are due right after the first introduction,
//! theirs are further along the same strip.
//!
//! Replay from Settings. Tests and screenshot runs never install this, so they
//! keep the window as it was.

use gpui::{
    AnyElement, App, Div, FontWeight, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
    relative, rems,
};
use gpui_component::{Icon, WindowExt as _, h_flex, v_flex};
use quadrant_core::settings::{FRIENDS_INTRODUCTION_DONE, INTRODUCTION_DONE};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    launcher,
    motion::{self, FADE, PAGE},
    pages::muted,
    social, theme,
    widgets::{self, heading},
};

/// What the window is showing of an introduction, if it is.
#[derive(Clone, Copy, Default)]
struct Introduction {
    shown: Option<Shown>,
    /// Closed in this run, even if the setting is still being written.
    first_closed: bool,
    friends_closed: bool,
    /// Friends weren't introduced yet when this was last looked up.
    friends_due: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shown {
    kind: Kind,
    step: usize,
    /// Came right after the first introduction, whose slides lie before it.
    after_first: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    FirstRun,
    Friends,
}

impl Global for Introduction {}

/// Redraws the app when an introduction comes or goes.
pub fn observe_in(window: &Window, cx: &mut gpui::Context<crate::app::QuadrantApp>) {
    cx.observe_global_in::<Introduction>(window, |_, _, cx| cx.notify())
        .detach();
}

/// One card of an introduction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    Packs,
    Apply,
    Play,
    PlayOnly,
    Search,
    Account,
    Launcher,
    Friends,
    FriendsCare,
    Together,
    Connect,
}

impl Step {
    fn icon(self) -> MdIcon {
        match self {
            Self::Welcome | Self::Account => MdIcon::Info,
            Self::Packs | Self::Apply => MdIcon::Check,
            Self::Play | Self::PlayOnly | Self::Together => MdIcon::SportsEsports,
            Self::Search => MdIcon::Search,
            Self::Launcher => MdIcon::Folder,
            Self::Friends | Self::FriendsCare => MdIcon::Group,
            Self::Connect => MdIcon::Public,
        }
    }

    fn title(self) -> SharedString {
        t(match self {
            Self::Welcome => "introductionWelcome",
            Self::Packs => "introductionPacks",
            Self::Apply => "introductionApply",
            Self::Play => "introductionPlay",
            Self::PlayOnly => "introductionPlayOnly",
            Self::Search => "introductionSearch",
            Self::Account => "introductionAccount",
            Self::Launcher => "introductionLauncher",
            Self::Friends => "introductionFriends",
            Self::FriendsCare => "introductionFriendsCare",
            Self::Together => "introductionTogether",
            Self::Connect => "introductionConnect",
        })
    }

    fn text(self) -> SharedString {
        t(match self {
            Self::Welcome => "introductionWelcomeText",
            Self::Packs => "introductionPacksText",
            Self::Apply => "introductionApplyText",
            Self::Play => "introductionPlayText",
            Self::PlayOnly => "introductionPlayOnlyText",
            Self::Search => "introductionSearchText",
            Self::Account => "introductionAccountText",
            Self::Launcher => "introductionLauncherText",
            Self::Friends => "introductionFriendsText",
            Self::FriendsCare => "introductionFriendsCareText",
            Self::Together => "introductionTogetherText",
            Self::Connect => "introductionConnectText",
        })
    }
}

fn first_run_steps(cx: &App) -> Vec<Step> {
    let mut steps = vec![Step::Welcome, Step::Packs];
    steps.push(if launcher::is_only(cx) {
        Step::PlayOnly
    } else if launcher::is_shown(cx) {
        Step::Play
    } else {
        Step::Apply
    });
    steps.extend([Step::Search, Step::Account]);
    if launcher::is_shown(cx) && !launcher::is_only(cx) {
        steps.push(Step::Launcher);
    }
    steps
}

fn friends_steps(cx: &App) -> Vec<Step> {
    let mut steps = vec![Step::Friends, Step::FriendsCare];
    if social::can_play_together(cx) {
        steps.extend([Step::Together, Step::Connect]);
    }
    steps
}

fn steps(kind: Kind, cx: &App) -> Vec<Step> {
    match kind {
        Kind::FirstRun => first_run_steps(cx),
        Kind::Friends => friends_steps(cx),
    }
}

fn state(cx: &App) -> Option<Introduction> {
    cx.try_global::<Introduction>().copied()
}

fn set(introduction: Introduction, cx: &mut App) {
    cx.set_global(introduction);
}

/// Starts looking for an introduction in every window of the app.
pub fn install(cx: &mut App) {
    cx.set_global(Introduction::default());
    cx.observe_new::<crate::app::QuadrantApp>(|_, window, cx| {
        if let Some(window) = window {
            window.defer(cx, look);
        }
    })
    .detach();
}

/// Whether an introduction is in front of the app.
pub fn is_shown(cx: &App) -> bool {
    state(cx).is_some_and(|it| it.shown.is_some())
}

/// Shows the first-run introduction again.
pub fn show_first_run(cx: &mut App) {
    show(Kind::FirstRun, cx);
}

/// Shows how friends and their connections work, if friends are shown.
pub fn show_friends(cx: &mut App) {
    if social::is_shown(cx) {
        show(Kind::Friends, cx);
    }
}

/// Puts one card of an introduction on screen, for a picture of it.
#[cfg(feature = "screenshot")]
pub fn preview(friends: bool, step: usize, cx: &mut App) {
    if cx.try_global::<Introduction>().is_none() {
        cx.set_global(Introduction::default());
    }
    let kind = if friends {
        Kind::Friends
    } else {
        Kind::FirstRun
    };
    let last = steps(kind, cx).len().saturating_sub(1);
    let Some(mut introduction) = state(cx) else {
        return;
    };
    introduction.shown = Some(Shown {
        kind,
        step: step.min(last),
        after_first: false,
    });
    set(introduction, cx);
}

/// How many cards that introduction has now.
#[cfg(feature = "screenshot")]
pub fn preview_len(friends: bool, cx: &App) -> usize {
    steps(
        if friends {
            Kind::Friends
        } else {
            Kind::FirstRun
        },
        cx,
    )
    .len()
}

/// Takes the introduction off, without writing that it was shown.
#[cfg(feature = "screenshot")]
pub fn preview_clear(cx: &mut App) {
    if let Some(mut introduction) = state(cx) {
        introduction.shown = None;
        set(introduction, cx);
    }
}

fn show(kind: Kind, cx: &mut App) {
    let Some(mut introduction) = state(cx) else {
        return;
    };
    introduction.shown = Some(Shown {
        kind,
        step: 0,
        after_first: false,
    });
    set(introduction, cx);
}

/// Looks whether an introduction is due, once nothing else is asked.
pub fn look(window: &mut Window, cx: &mut App) {
    hide_gone(cx);
    let Some(introduction) = state(cx) else {
        return;
    };
    if introduction.shown.is_some() || window.has_active_dialog(cx) {
        return;
    }
    let first_closed = introduction.first_closed;
    let friends_closed = introduction.friends_closed;
    let due = Backend::global(cx).run(cx, |host| async move {
        let first = !host.setting(&INTRODUCTION_DONE)?;
        let friends = !host.setting(&FRIENDS_INTRODUCTION_DONE)?;
        Ok((first, friends))
    });
    window
        .spawn(cx, async move |cx| {
            let Ok((first, friends)) = due.await else {
                return;
            };
            let _ = cx.update(|window, cx| {
                if let Some(mut introduction) = state(cx) {
                    introduction.friends_due = friends;
                    set(introduction, cx);
                }
                if is_shown(cx) || window.has_active_dialog(cx) {
                    return;
                }
                if first && !first_closed {
                    show(Kind::FirstRun, cx);
                } else if friends && !friends_closed && social::is_shown(cx) {
                    show(Kind::Friends, cx);
                }
            });
        })
        .detach();
}

fn go(by: isize, window: &mut Window, cx: &mut App) {
    let Some(introduction) = state(cx) else {
        return;
    };
    let Some(shown) = introduction.shown else {
        return;
    };
    let last = steps(shown.kind, cx).len().saturating_sub(1);
    let next = shown.step as isize + by;
    if next < 0 {
        return;
    }
    if next as usize > last {
        finish(shown.kind, window, cx);
        return;
    }
    set(
        Introduction {
            shown: Some(Shown {
                step: next as usize,
                ..shown
            }),
            ..introduction
        },
        cx,
    );
}

fn finish(kind: Kind, window: &mut Window, cx: &mut App) {
    let Some(mut introduction) = state(cx) else {
        return;
    };
    match kind {
        Kind::FirstRun => introduction.first_closed = true,
        Kind::Friends => introduction.friends_closed = true,
    }
    let friends_follow = kind == Kind::FirstRun
        && introduction.friends_due
        && !introduction.friends_closed
        && social::is_shown(cx);
    introduction.shown = friends_follow.then_some(Shown {
        kind: Kind::Friends,
        step: 0,
        after_first: true,
    });
    set(introduction, cx);
    let first = kind == Kind::FirstRun;
    Backend::global(cx).save(cx, "remember the introduction", move |values| {
        if first {
            INTRODUCTION_DONE.write(values, true);
        } else {
            FRIENDS_INTRODUCTION_DONE.write(values, true);
        }
    });
    look(window, cx);
}

/// One slide, as wide as the strip's window.
fn slide(step: Step, index: usize) -> Div {
    v_flex()
        .debug_selector(move || format!("introduction-slide-{index}"))
        .w_full()
        .flex_none()
        .px_6()
        .gap_3()
        .child(
            Icon::new(step.icon())
                .size_8()
                .text_color(theme::palette().primary),
        )
        .child(
            heading(step.title())
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(div().text_color(theme::palette().text).child(step.text()))
}

/// The overlay, while an introduction is shown.
pub fn overlay(cx: &App) -> Option<AnyElement> {
    let shown = state(cx)?.shown?;
    if shown.kind == Kind::Friends && !social::is_shown(cx) {
        return None;
    }
    let all = steps(shown.kind, cx);
    if all.is_empty() {
        return None;
    }
    let step = shown.step.min(all.len() - 1);
    let last = step + 1 == all.len();
    let heading_text = match shown.kind {
        Kind::FirstRun => t("introductionTitle"),
        Kind::Friends => t("introductionFriendsTitle"),
    };
    let progress = t_with(
        "introductionStep",
        &[
            ("current", &(step + 1).to_string()),
            ("total", &all.len().to_string()),
        ],
    );
    let next_label = if last {
        t("introductionDone")
    } else {
        t("next")
    };
    let mut slides = if shown.after_first {
        first_run_steps(cx)
    } else {
        Vec::new()
    };
    let at = slides.len() + step;
    slides.extend(all);
    let strip = h_flex().relative().w_full().items_start().children(
        slides
            .into_iter()
            .enumerate()
            .map(|(index, step)| slide(step, index)),
    );
    let strip = motion::gliding(strip, "introduction-strip", at as f32, |strip, at| {
        strip.left(relative(-at))
    });
    let card = theme::card(
        v_flex()
            .w(rems(32.))
            .max_w_full()
            .p_6()
            .gap_4()
            .rounded(theme::radius_card())
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(heading(heading_text).text_lg())
                    .child(muted(progress)),
            )
            // As wide as the card, so that slides go out at its edges.
            .child(div().mx_neg_6().overflow_hidden().child(strip))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .child(
                        widgets::pill_button(
                            "introduction-skip",
                            theme::Tone::Neutral,
                            t("introductionSkip"),
                            None,
                            cx,
                        )
                        .debug_selector(|| "introduction-skip".into())
                        .on_click(|_, window, cx| {
                            let Some(kind) = state(cx).and_then(|it| it.shown).map(|it| it.kind)
                            else {
                                return;
                            };
                            finish(kind, window, cx);
                        }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(step > 0, |row| {
                                row.child(
                                    widgets::pill_button(
                                        "introduction-back",
                                        theme::Tone::Neutral,
                                        t("introductionBack"),
                                        None,
                                        cx,
                                    )
                                    .debug_selector(|| "introduction-back".into())
                                    .on_click(|_, window, cx| go(-1, window, cx)),
                                )
                            })
                            .child(
                                widgets::pill_button(
                                    "introduction-next",
                                    theme::Tone::Positive,
                                    next_label,
                                    None,
                                    cx,
                                )
                                .debug_selector(|| "introduction-next".into())
                                .on_click(|_, window, cx| go(1, window, cx)),
                            ),
                    ),
            ),
    );

    let card = div()
        .id("introduction")
        .debug_selector(|| "introduction".into())
        .child(card);
    let card = motion::entering(card, "introduction-card", PAGE);

    let overlay = div()
        .id("introduction-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .bg(theme::palette().page.opacity(0.72))
        .child(card);
    Some(motion::entering(overlay, "introduction-dim", FADE).into_any_element())
}

/// Closes a friends introduction that is no longer offered, without marking it
/// done, so it can come back when friends are shown again.
pub fn hide_gone(cx: &mut App) {
    let Some(mut introduction) = state(cx) else {
        return;
    };
    if introduction
        .shown
        .is_some_and(|shown| shown.kind == Kind::Friends && !social::is_shown(cx))
    {
        introduction.shown = None;
        set(introduction, cx);
    }
}

#[cfg(test)]
mod tests;
