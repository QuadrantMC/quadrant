//! What asks for a Quadrant ID while everybody has the launcher and nobody is
//! signed in.

use gpui::{
    App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex, v_flex};

use super::{SignIn, register};
use crate::{
    assets::MdIcon,
    dialog::{self, Ask},
    i18n::t,
    launcher,
    motion::{PART, arriving},
    theme::{self, Tone},
    widgets::{self, Button, Inside},
};

/// Says what the launcher does and that it needs a Quadrant ID, over the list
/// of what could be played. It is only there while
/// [`launcher::needs_sign_in`], so it can stay in the page.
pub struct SignInCard {
    sign_in: Entity<SignIn>,
}

impl SignInCard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let sign_in = SignIn::global(cx);
        cx.observe(&sign_in, |_, _, cx| cx.notify()).detach();
        launcher::observe(cx, |_: &mut Self, cx| cx.notify());
        Self { sign_in }
    }
}

impl Render for SignInCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !launcher::needs_sign_in(cx) {
            return div();
        }
        let p = theme::palette();
        let failure = self.sign_in.read(cx).failure().cloned();
        let about = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(
                widgets::heading(t("playFromQuadrant"))
                    .text_lg()
                    .font_weight(FontWeight::EXTRA_BOLD),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(p.text_muted)
                    .child(t("playFromQuadrantText")),
            );
        let failed = failure.is_some();
        let failure = widgets::strip_below(
            failure.map(widgets::note),
            Inside::all(1.25),
            theme::radius_panel(),
        );
        div().child(
            widgets::panel()
                .debug_selector(|| "sign-in-card".into())
                .w_full()
                .p_5()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    h_flex()
                        .gap_4()
                        .child(
                            Icon::new(MdIcon::SportsEsports)
                                .flex_none()
                                .size(rems(2.75))
                                .text_color(p.positive),
                        )
                        .child(about),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(button("sign-in-card", "signIn", Tone::Positive, cx))
                        .child(create_button(cx)),
                )
                .children(failure.map(|strip| arriving(strip, "failure", failed, PART))),
        )
    }
}

/// Starts the sign-in, and turns until the browser opens.
fn button(name: &str, label: &str, tone: Tone, cx: &mut App) -> Button {
    let starting = SignIn::global(cx).read(cx).is_starting();
    let name = SharedString::from(format!("start-{name}"));
    let selector = name.to_string();
    widgets::pill_button(name, tone, t(label), None, cx)
        .debug_selector(move || selector)
        .loading(starting)
        .map(widgets::disabled_when(starting))
        .on_click(|_, _, cx| SignIn::start(cx))
}

/// Opens the browser where a Quadrant ID is made.
fn create_button(cx: &App) -> Button {
    let (name, label) = ("create-quadrant-id", t("createQuadrantId"));
    widgets::pill_button(name, Tone::Control, label, Some(MdIcon::OpenInNew), cx)
        .debug_selector(|| name.into())
        .on_click(|_, _, cx| register(cx))
}

/// The button of something that can only be played, where Play would be. Its
/// view observes the [`SignIn`].
pub fn to_play(name: &str, cx: &mut App) -> Button {
    button(name, "signInToPlay", Tone::Control, cx)
}

/// Whether what the user wants needs a Quadrant ID first, which it then asks
/// for instead.
pub fn asks_first(window: &mut Window, cx: &mut App) -> bool {
    if !launcher::needs_sign_in(cx) {
        return false;
    }
    let body = dialog::text(t("playFromQuadrantText"));
    Ask::new(t("playFromQuadrant"), t("signIn"))
        .of_launcher()
        .open(body, |_, cx| SignIn::start(cx), window, cx);
    true
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{backend::Backend, session::Session, test_app};

    /// A page with the card over a button that can only play.
    struct Page(Entity<SignInCard>);

    impl Page {
        fn new(cx: &mut Context<Self>) -> Self {
            Self(cx.new(SignInCard::new))
        }
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let needs_sign_in = launcher::needs_sign_in(cx);
            v_flex()
                .size_full()
                .child(self.0.clone())
                .children(needs_sign_in.then(|| to_play("entry", cx)))
        }
    }

    fn shows(part: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(part).is_some()
    }

    #[gpui::test]
    fn the_card_goes_with_a_sign_in_and_comes_back_after_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx, _of_all) =
            test_app::open_to_everybody("card", dir.path(), cx, |_, cx| Page::new(cx));
        assert!(shows("sign-in-card", &mut cx) && shows("start-entry", &mut cx));

        let _account = test_app::sign_in("card-token", &["launcher"], &mut cx);
        test_app::wait_for(&mut cx, "the sign-in", |cx| !shows("sign-in-card", cx));
        assert!(!shows("start-entry", &mut cx));
        cx.update(|_, cx| assert!(launcher::is_shown(cx)));

        let signs_out = cx.update(|_, cx| {
            Backend::global(cx).run(cx, |host| async move { host.clear_account_token().await })
        });
        test_app::wait_for(&mut cx, "the card", |cx| shows("sign-in-card", cx));
        drop(signs_out);
    }

    #[gpui::test]
    fn it_all_goes_when_fewer_people_have_it_again(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx, mut of_all) =
            test_app::open_to_everybody("fewer", dir.path(), cx, |_, cx| Page::new(cx));
        assert!(cx.update(asks_first));
        test_app::wait_for(&mut cx, "the question", |cx| shows("confirm", cx));

        of_all.delete();
        test_app::serve_features_of_all("fewer", &[]);
        // As the Account page does when it is opened.
        cx.update(|_, cx| Session::global(cx).update(cx, |session, cx| session.revalidate(cx)));
        test_app::wait_for(&mut cx, "the end of it", |cx| !shows("sign-in-card", cx));
        cx.update(|_, cx| assert!(!launcher::is_shown(cx)));
        test_app::at_rest(&mut cx);
        assert!(!shows("confirm", &mut cx));
    }

    /// The test has no Quadrant ID client, so a sign-in fails at once.
    #[gpui::test]
    fn a_failed_sign_in_says_why_on_the_card(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx, _of_all) =
            test_app::open_to_everybody("fails", dir.path(), cx, |_, cx| Page::new(cx));
        let before = cx.debug_bounds("sign-in-card").unwrap();
        test_app::click(&mut cx, "start-entry");
        test_app::wait_for(&mut cx, "the reason", |cx| {
            cx.run_until_parked();
            cx.debug_bounds("sign-in-card").unwrap().size.height > before.size.height
        });

        test_app::click(&mut cx, "create-quadrant-id");
        let opened = cx.opened_url().unwrap();
        assert_eq!(opened, "https://mrquantumoff.dev/account/register");
    }

    #[gpui::test]
    fn asking_starts_the_sign_in(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx, _of_all) =
            test_app::open_to_everybody("asks", dir.path(), cx, |_, cx| Page::new(cx));
        assert!(cx.update(asks_first));
        test_app::wait_for(&mut cx, "the question", |cx| shows("confirm", cx));
        test_app::at_rest(&mut cx);
        test_app::press_keys("enter", &mut cx);
        test_app::wait_for(&mut cx, "the sign-in", |cx| {
            let sign_in = cx.update(|_, cx| SignIn::global(cx));
            sign_in.read_with(cx, |sign_in, _| sign_in.failure().is_some())
        });
    }
}
