//! What the Account page shows while nobody is signed in: what a Quadrant ID is
//! for, beside the buttons that sign in and make one.

use gpui::{
    App, Div, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, accesskit::Role, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex, v_flex};

use super::{TERMS_URL, column};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    launcher,
    motion::{PART, arriving},
    sign_in::{self, SignIn},
    theme::{self, Colors, Tone},
    widgets::{self, Inside},
};

/// The padding of the card and of the box in it, and what is between its
/// columns, in rems.
const AROUND: f32 = 1.5;

/// The card, with `failure` across its bottom.
pub fn card(failure: Option<SharedString>, cx: &mut App) -> Div {
    let failed = failure.is_some();
    let failure = widgets::strip_below(
        failure.map(widgets::note),
        Inside::all(AROUND),
        theme::radius_panel(),
    );
    let columns = h_flex()
        .w_full()
        .flex_wrap()
        .items_stretch()
        .gap(rems(AROUND))
        .child(column(1., 17.).child(reasons(cx)))
        .child(column(1., 17.).child(ways_in(cx)));
    div().w_full().max_w(rems(56.)).px_4().child(
        widgets::panel()
            .debug_selector(|| "signed-out".into())
            .w_full()
            .p(rems(AROUND))
            .flex()
            .flex_col()
            .gap(rems(AROUND))
            .child(columns)
            .children(failure.map(|strip| arriving(strip, "failure", failed, PART))),
    )
}

/// What a Quadrant ID is for. What needs the launcher is only there with it.
fn reasons(cx: &App) -> Div {
    let of_launcher = [
        (MdIcon::SportsEsports, "idPlay", "idPlayText"),
        (MdIcon::Person, "idSkins", "idSkinsText"),
    ];
    let of_all = [
        (MdIcon::Sync, "idModpacks", "idModpacksText"),
        (MdIcon::Share, "idShare", "idShareText"),
        (MdIcon::Settings, "idSettings", "idSettingsText"),
    ];
    let of_launcher = launcher::is_shown(cx).then_some(of_launcher);
    v_flex().flex_1().justify_center().gap_4().children(
        of_launcher
            .into_iter()
            .flatten()
            .chain(of_all)
            .map(|(icon, title, text)| reason(icon, title, text)),
    )
}

fn reason(icon: MdIcon, title: &'static str, text: &str) -> Div {
    let p = theme::palette();
    h_flex()
        .debug_selector(move || title.into())
        .w_full()
        .gap_4()
        .child(
            Icon::new(icon)
                .flex_none()
                .size_6()
                .text_color(p.text_muted),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::BOLD).child(t(title)))
                .child(div().text_sm().text_color(p.text_muted).child(t(text))),
        )
}

/// The heading and the buttons, over the terms that either of them accepts.
fn ways_in(cx: &mut App) -> Div {
    let starting = SignIn::global(cx).read(cx).is_starting();
    let sign_in = widgets::pill_button(
        "sign-in",
        Tone::Primary,
        t("signInWithBrowser"),
        Some(MdIcon::OpenInNew),
        cx,
    )
    .debug_selector(|| "sign-in".into())
    .w_full()
    .loading(starting)
    .map(widgets::disabled_when(starting))
    .on_click(|_, _, cx| SignIn::start(cx));
    let register = widgets::pill_button("register", Tone::Neutral, t("createQuadrantId"), None, cx)
        .debug_selector(|| "register".into())
        .w_full()
        .on_click(|_, _, cx| sign_in::register(cx));
    v_flex()
        .flex_1()
        .justify_center()
        .gap_4()
        .p(rems(AROUND))
        .rounded(theme::radius_card())
        .bg(theme::palette().card)
        .child(
            widgets::heading(t("signInToQuadrantId"))
                .text_center()
                .text_2xl()
                .font_weight(FontWeight::EXTRA_BOLD),
        )
        .child(sign_in)
        .child(register)
        .child(terms())
}

/// The sentence about the terms, which opens them. Their name stands out.
fn terms() -> impl IntoElement {
    let p = theme::palette();
    let name = t("quadrantIdTerms");
    let text = t_with("acceptQuadrantIdTerms", &[("terms", &name)]);
    // Not underlined: gpui draws the line of a centered text that wraps from the
    // edge of its box.
    let stands_out = HighlightStyle {
        color: Some(p.text.into()),
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    };
    let name = text
        .find(name.as_ref())
        .map(|start| (start..start + name.len(), stands_out));
    let link = div()
        .id("terms")
        .debug_selector(|| "terms".into())
        .role(Role::Link)
        .aria_label(text.clone())
        .tab_index(0)
        .focus_visible(|link| link.bg(p.card_hover))
        .w_full()
        .rounded(theme::radius_tile())
        .cursor_pointer()
        .text_sm()
        .text_center()
        .on_click(|_, _, cx| cx.open_url(TERMS_URL));
    let clear = p.card_hover.alpha(0.);
    let colors = Colors {
        hover_label: p.text,
        ..Colors::new(clear, clear, p.text_muted)
    };
    widgets::glow(link, colors).child(StyledText::new(text).with_highlights(name))
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::AccountPage;
    use crate::test_app;

    const OF_ALL: [&str; 3] = ["idModpacks", "idShare", "idSettings"];

    fn shows(name: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    }

    #[gpui::test]
    fn what_the_launcher_adds_is_only_told_where_it_is_shown(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, cx| AccountPage::new(cx));
        test_app::wait_for(&mut cx, "the card", |cx| shows("signed-out", cx));
        assert!(OF_ALL.into_iter().all(|name| shows(name, &mut cx)));
        assert!(!shows("idPlay", &mut cx) && !shows("idSkins", &mut cx));
    }

    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn the_reasons_are_evenly_spaced_once_everybody_has_the_launcher(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx, _of_all) =
            test_app::open_to_everybody("reasons", dir.path(), cx, |_, cx| AccountPage::new(cx));
        test_app::wait_for(&mut cx, "the card", |cx| shows("idPlay", cx));
        test_app::at_rest(&mut cx);
        let rows = ["idPlay", "idSkins"].into_iter().chain(OF_ALL);
        let rows: Vec<_> = rows.map(|name| cx.debug_bounds(name).unwrap()).collect();
        let gap = rows[1].top() - rows[0].bottom();
        for pair in rows.windows(2) {
            assert_eq!(pair[1].top() - pair[0].bottom(), gap);
        }
    }

    /// The test has no Quadrant ID client, so a sign-in fails at once.
    #[gpui::test]
    fn its_buttons_work_and_a_failure_is_told_on_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, cx| AccountPage::new(cx));
        test_app::wait_for(&mut cx, "the card", |cx| shows("signed-out", cx));
        test_app::at_rest(&mut cx);
        for (name, url) in [
            ("register", "https://mrquantumoff.dev/account/register"),
            ("terms", super::TERMS_URL),
        ] {
            test_app::click(&mut cx, name);
            assert_eq!(cx.opened_url().as_deref(), Some(url));
        }
        let before = cx.debug_bounds("signed-out").unwrap().size.height;
        test_app::click(&mut cx, "sign-in");
        test_app::wait_for(&mut cx, "the reason", |cx| {
            cx.run_until_parked();
            // It makes way for a moment while the account is read again.
            cx.debug_bounds("signed-out")
                .is_some_and(|card| card.size.height > before)
        });
    }
}
