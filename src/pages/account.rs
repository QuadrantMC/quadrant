//! The Account page: Quadrant ID sign-in, the signed-in account and the
//! Minecraft accounts connected to it. The uploaded mods and the skins of a
//! Minecraft account are shown in its place.

use gpui::{
    App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, relative, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::account::id::AccountInfo;
use quadrant_host::QuadrantHost;

use crate::{
    assets::MdIcon,
    i18n::t,
    loadable::Loadable,
    motion::{PAGE, PART, arriving, entering},
    ops::{self, InFlight, op_button},
    prefs::Prefs,
    session::Session,
    sign_in::{self, SignIn},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Inside},
};

#[cfg(feature = "launcher")]
pub mod minecraft;
mod uploads;

#[cfg(feature = "launcher")]
use minecraft::{
    Asks, MinecraftSection,
    skins::{self, SkinsPage},
};

const ACCOUNT_URL: &str = "https://mrquantumoff.dev/account";
pub const TERMS_URL: &str = "https://usequadrant.dev/terms";

#[derive(Clone)]
struct SignOut;

impl ops::Op for SignOut {
    type Done = ();

    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        host.clear_account_token().await
    }

    fn ended(&self, result: &Result<(), SharedString>, cx: &mut App) {
        if let Err(error) = result {
            snackbar::show(cx, SnackbarKind::Error, error.clone());
        }
        Session::global(cx).update(cx, |session, cx| session.refresh(cx));
    }
}

/// What the page shows of the account.
enum Part {
    Account,
    Uploads,
    #[cfg(feature = "launcher")]
    Skins(Entity<SkinsPage>),
}

pub struct AccountPage {
    session: Entity<Session>,
    sign_in: Entity<SignIn>,
    /// The uploaded mods of the signed-in account.
    uploads: Option<Entity<uploads::UploadsSection>>,
    /// The Minecraft accounts of the signed-in account, whose id is beside them.
    #[cfg(feature = "launcher")]
    minecraft: Option<(String, Entity<MinecraftSection>)>,
    part: Part,
    /// Times another part was opened or left since the page was shown. Each
    /// plays the entrance a page switch does.
    entrances: usize,
    _session_changed: Subscription,
}

impl AccountPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        InFlight::<SignOut>::follow(cx);
        let session = Session::global(cx);
        let sign_in = SignIn::global(cx);
        cx.observe(&sign_in, |_, _, cx| cx.notify()).detach();
        let session_changed = cx.observe(&session, |this, _, cx| {
            this.match_uploads(cx);
            #[cfg(feature = "launcher")]
            this.match_minecraft(cx);
            cx.notify();
        });
        #[cfg(feature = "launcher")]
        crate::launcher::observe(cx, |this: &mut Self, cx| {
            this.match_minecraft(cx);
            cx.notify();
        });
        let mut page = Self {
            session,
            sign_in,
            uploads: None,
            #[cfg(feature = "launcher")]
            minecraft: None,
            part: Part::Account,
            entrances: 0,
            _session_changed: session_changed,
        };
        page.match_uploads(cx);
        #[cfg(feature = "launcher")]
        page.match_minecraft(cx);
        page
    }

    /// Asks who is signed in again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        // The app plays the entrance of a page it shows again.
        self.entrances = 0;
        self.session
            .update(cx, |session, cx| session.revalidate(cx));
        if let Some(uploads) = &self.uploads {
            uploads.update(cx, |uploads, cx| uploads.refresh(cx));
        }
        #[cfg(feature = "launcher")]
        if let Some((_, minecraft)) = &self.minecraft {
            minecraft.update(cx, |minecraft, cx| minecraft.reopen(cx));
        }
        #[cfg(feature = "launcher")]
        if let Part::Skins(skins) = &self.part {
            skins.update(cx, |skins, cx| skins.refresh(cx));
        }
    }

    #[cfg_attr(not(feature = "launcher"), expect(unused_variables))]
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        match &self.part {
            Part::Account => None,
            Part::Uploads => Some(t("uploadedModsTitle")),
            #[cfg(feature = "launcher")]
            Part::Skins(skins) => Some(skins.read(cx).title(cx)),
        }
    }

    /// Goes back from another part to the account; false when already there.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.part, Part::Account) {
            return false;
        }
        // The skins may have changed whose head is shown.
        #[cfg(feature = "launcher")]
        if let (Part::Skins(_), Some((_, minecraft))) = (&self.part, &self.minecraft) {
            minecraft.update(cx, |minecraft, cx| minecraft.refresh(cx));
        }
        self.show(Part::Account, cx);
        true
    }

    fn show(&mut self, part: Part, cx: &mut Context<Self>) {
        self.part = part;
        self.entrances += 1;
        cx.notify();
    }

    fn manage_uploads(&mut self, cx: &mut Context<Self>) {
        if let Some(uploads) = &self.uploads {
            uploads.update(cx, |uploads, cx| uploads.refresh(cx));
        }
        self.show(Part::Uploads, cx);
    }

    #[cfg(feature = "launcher")]
    fn do_for_minecraft(&mut self, asks: &Asks, cx: &mut Context<Self>) {
        match asks {
            Asks::SignInAgain => SignIn::start(cx),
            Asks::Skins { id, name } => {
                let skins = cx.new(|cx| SkinsPage::new(*id, name.clone(), cx));
                cx.subscribe(&skins, |this, _, _: &skins::Back, cx| {
                    this.back(cx);
                })
                .detach();
                self.show(Part::Skins(skins), cx);
            }
        }
    }

    /// Keeps the uploads exactly while someone is signed in. An account that
    /// may no longer upload can still list and delete its files.
    fn match_uploads(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let signed_in = match session.account() {
            Loadable::Ready(account) => account.is_some(),
            Loadable::Failed(_) => false,
            // A re-check keeps what is shown until it answers.
            Loadable::Idle | Loadable::Loading => return,
        };
        match (signed_in, &self.uploads) {
            (true, None) => {
                let uploads = cx.new(uploads::UploadsSection::new);
                // Its files decide whether the account offers them.
                cx.observe(&uploads, |_, _, cx| cx.notify()).detach();
                self.uploads = Some(uploads);
            }
            (false, Some(_)) => {
                self.uploads = None;
                if matches!(self.part, Part::Uploads) {
                    self.part = Part::Account;
                }
            }
            _ => {}
        }
    }

    /// Keeps a Minecraft section of whoever is signed in. Another account gets
    /// a new one, so nothing of the last one's is shown or still under way.
    /// There is none while the launcher is hidden.
    #[cfg(feature = "launcher")]
    fn match_minecraft(&mut self, cx: &mut Context<Self>) {
        if !crate::launcher::is_shown(cx) {
            self.leave_minecraft();
            return;
        }
        let id = match self.session.read(cx).account() {
            Loadable::Ready(account) => account.as_ref().map(|account| account.id.clone()),
            // The account is most likely still the same, and a connection may
            // be waiting for the browser.
            Loadable::Failed(_) | Loadable::Idle | Loadable::Loading => return,
        };
        if self.minecraft.as_ref().map(|(id, _)| id) == id.as_ref() {
            return;
        }
        self.leave_minecraft();
        self.minecraft = id.map(|id| {
            let section = cx.new(MinecraftSection::new);
            cx.subscribe(&section, |this, _, asks, cx| {
                this.do_for_minecraft(asks, cx)
            })
            .detach();
            (id, section)
        });
    }

    #[cfg(feature = "launcher")]
    fn leave_minecraft(&mut self) {
        self.minecraft = None;
        if matches!(self.part, Part::Skins(_)) {
            self.part = Part::Account;
        }
    }

    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn preview_skins(&mut self, skins: Entity<SkinsPage>, cx: &mut Context<Self>) {
        self.show(Part::Skins(skins), cx);
    }

    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn minecraft(&self) -> Option<Entity<MinecraftSection>> {
        self.minecraft.as_ref().map(|(_, section)| section.clone())
    }

    /// Whether the account offers its uploads: it may make some, or has some
    /// left from when it could.
    fn offers_uploads(&self, info: &AccountInfo, cx: &App) -> bool {
        info.can_upload_mods
            || self
                .uploads
                .as_ref()
                .is_some_and(|uploads| uploads.read(cx).has_files())
    }

    fn render_checking(&self) -> Div {
        v_flex()
            .w(relative(0.75))
            .max_w(rems(56.))
            .items_center()
            .px_6()
            .py_10()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .child(widgets::circular_progress("progress"))
            .child(
                widgets::heading(t("loadingAccount"))
                    .mt_6()
                    .text_2xl()
                    .font_weight(FontWeight::EXTRA_BOLD),
            )
            .child(
                div()
                    .mt_4()
                    .text_lg()
                    .text_color(theme::palette().text_muted)
                    .child(t("loadingAccountDetails")),
            )
    }

    fn render_signed_in(&self, info: &AccountInfo, cx: &mut Context<Self>) -> Div {
        let p = theme::palette();
        let edit = widgets::small_pill_button("edit-account", Tone::Primary, t("edit"), None, cx)
            .debug_selector(|| "edit-account".into())
            .on_click(|_, _, cx| cx.open_url(ACCOUNT_URL));
        let sign_out =
            widgets::small_pill_button("sign-out", Tone::Control, t("signout"), None, cx)
                .debug_selector(|| "sign-out".into());
        let line = |(label, value): (&str, SharedString)| {
            div()
                .text_sm()
                .text_color(p.text_muted)
                .child(format!("{}: {value}", t(label)))
        };
        let who = v_flex()
            .flex_1()
            .min_w(rems(14.))
            .gap_0p5()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(Prefs::hide(&info.name, cx)),
            )
            .children(account_lines(info, cx).into_iter().map(line));
        let card =
            widgets::panel()
                .debug_selector(|| "account-card".into())
                .w_full()
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    widgets::heading("Quadrant ID")
                        .text_lg()
                        .font_weight(FontWeight::EXTRA_BOLD),
                )
                .child(h_flex().w_full().flex_wrap().gap_3().child(who).child(
                    h_flex().gap_2().child(edit).child(op_button(
                        sign_out,
                        SignOut,
                        ops::start,
                        cx,
                    )),
                ))
                .when(self.offers_uploads(info, cx), |this| {
                    this.child(
                        widgets::block_button(
                            "manage-uploads",
                            Tone::Control,
                            t("uploadedModsManage"),
                            Some(MdIcon::CloudUpload),
                        )
                        .debug_selector(|| "manage-uploads".into())
                        .on_click(cx.listener(|this, _, _, cx| this.manage_uploads(cx))),
                    )
                });
        let page = h_flex().w_full().flex_wrap().items_start().px_4().gap_3();
        #[cfg(feature = "launcher")]
        if let Some((_, minecraft)) = &self.minecraft
            && minecraft.read(cx).has_card()
        {
            return page
                .max_w(rems(76.))
                .child(column(2., 20.).child(card))
                .child(column(3., 29.).child(minecraft.clone()));
        }
        page.max_w(rems(56.)).child(card)
    }

    fn render_signed_out(&self, warning: Option<SharedString>, cx: &mut Context<Self>) -> Div {
        let starting = self.sign_in.read(cx).is_starting();
        v_flex()
            .w_full()
            .max_w(rems(42.))
            .px_4()
            .child(
                v_flex()
                    .my_4()
                    .px_4()
                    .pt_2()
                    .pb_2()
                    .gap_2()
                    .rounded(theme::radius_card())
                    .bg(theme::palette().surface)
                    .child(
                        widgets::heading(t("signIn"))
                            .text_2xl()
                            .font_weight(FontWeight::EXTRA_BOLD),
                    )
                    .children(widgets::strip_below(
                        warning.map(widgets::note),
                        Inside {
                            bottom: 0.5,
                            ..Inside::all(1.)
                        },
                        theme::radius_card(),
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_4()
                    .child(
                        widgets::pill_button(
                            "sign-in",
                            Tone::Primary,
                            t("signInWithOAuth"),
                            None,
                            cx,
                        )
                        .flex_1()
                        .loading(starting)
                        .map(widgets::disabled_when(starting))
                        .on_click(|_, _, cx| SignIn::start(cx)),
                    )
                    .child(
                        widgets::block_button(
                            "register",
                            Tone::Neutral,
                            t("dontHaveAccount"),
                            None,
                        )
                        .flex_1()
                        .min_w(rems(16.))
                        .min_h_10()
                        .px_4()
                        .on_click(|_, _, cx| sign_in::register(cx)),
                    ),
            )
            .child(
                div().mt_4().w_full().child(
                    widgets::block_button(
                        "privacy",
                        Tone::Neutral,
                        t("acceptQuadrantIDTOS"),
                        Some(MdIcon::OpenInBrowser),
                    )
                    .text_lg()
                    .on_click(|_, _, cx| cx.open_url(TERMS_URL)),
                ),
            )
    }
}

impl Render for AccountPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_content(cx);
        if self.entrances == 0 {
            return content.into_any_element();
        }
        // Back at the account as from a page further in.
        let play = PAGE.from_above_if(matches!(self.part, Part::Account));
        entering(content, ("account-entrance", self.entrances), play).into_any_element()
    }
}

/// A column with `share` of the page's width. The columns stand below each
/// other where one would get less than its `least`, in rems.
#[cfg(feature = "launcher")]
fn column(share: f32, least: f32) -> Div {
    let mut column = div().flex_basis(rems(0.)).min_w(rems(least));
    column.style().flex_grow = Some(share);
    column
}

impl AccountPage {
    fn render_content(&mut self, cx: &mut Context<Self>) -> Div {
        #[cfg(feature = "launcher")]
        if let Part::Skins(skins) = &self.part {
            return div().size_full().child(skins.clone());
        }
        if let (Part::Uploads, Some(uploads)) = (&self.part, self.uploads.clone()) {
            let page = v_flex()
                .w_full()
                .px_4()
                .pt_2()
                .pb_5()
                .gap_3()
                .items_start()
                .child(
                    widgets::cancel_button("back", t("cancel"), cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.back(cx);
                        },
                    )),
                )
                .child(uploads);
            return div().size_full().child(
                div()
                    .id("uploads-page")
                    .debug_selector(|| "uploads-page".into())
                    .size_full()
                    .overflow_y_scrollbar()
                    .child(page),
            );
        }
        let body = match self.session.read(cx).account() {
            Loadable::Idle | Loadable::Loading => None,
            Loadable::Ready(Some(info)) => Some(Ok(info.clone())),
            Loadable::Ready(None) => Some(Err(None)),
            // An account that couldn't be read offers a fresh sign-in and says
            // what went wrong.
            Loadable::Failed(error) => Some(Err(Some(error.clone()))),
        };
        let known = body.is_some();
        let body = match body {
            None => self.render_checking(),
            Some(Ok(info)) => self.render_signed_in(&info, cx),
            Some(Err(unreadable)) => {
                let failure = self.sign_in.read(cx).failure().cloned();
                self.render_signed_out(failure.or(unreadable), cx)
            }
        };
        div().size_full().child(
            div()
                .id("account-page")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .w_full()
                        .min_h_full()
                        .py_4()
                        .items_center()
                        .justify_center()
                        .child(arriving(body, "body", known, PART)),
                ),
        )
    }
}

/// The account page's lines, by locale key. The API sends an empty email to
/// a token without the email scope, which the desktop sign-in doesn't ask
/// for, so that line is left out rather than shown blank.
fn account_lines(info: &AccountInfo, cx: &App) -> Vec<(&'static str, SharedString)> {
    let mut lines = Vec::with_capacity(4);
    if !info.email.is_empty() {
        lines.push(("email", Prefs::hide(&info.email, cx)));
    }
    lines.extend([
        ("username", Prefs::hide(&info.login, cx)),
        ("syncLimit", info.quadrant_sync_limit.to_string().into()),
        ("shareLimit", info.quadrant_share_limit.to_string().into()),
    ]);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(email: &str) -> AccountInfo {
        AccountInfo {
            id: String::new(),
            name: "Alex".into(),
            email: email.into(),
            quadrant_sync_limit: 2,
            quadrant_share_limit: 3,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
            features: Vec::new(),
        }
    }

    #[gpui::test]
    fn an_empty_email_has_no_line_and_streamer_mode_hides_who_it_is(cx: &mut gpui::TestAppContext) {
        let lines = |email, streamer_mode, cx: &mut App| {
            cx.set_global(Prefs {
                streamer_mode,
                ..Prefs::default()
            });
            account_lines(&info(email), cx)
        };
        cx.update(|cx| {
            let line = |label, value: &'static str| (label, SharedString::from(value));
            let limits = [line("syncLimit", "2"), line("shareLimit", "3")];
            assert_eq!(
                lines("", false, cx),
                [&[line("username", "alex")], &limits[..]].concat()
            );
            assert_eq!(
                lines("alex@example.com", false, cx),
                [
                    &[line("email", "alex@example.com"), line("username", "alex")],
                    &limits[..]
                ]
                .concat()
            );
            assert_eq!(
                lines("alex@example.com", true, cx),
                [
                    &[line("email", "••••••"), line("username", "••••••")],
                    &limits[..]
                ]
                .concat()
            );
        });
    }

    #[gpui::test]
    fn an_account_that_may_no_longer_upload_still_reaches_its_files(cx: &mut gpui::TestAppContext) {
        for (can_upload_mods, files, offered) in
            [(false, 1, true), (false, 0, false), (true, 0, true)]
        {
            let dir = tempfile::tempdir().unwrap();
            let (page, mut cx) =
                crate::test_app::open(dir.path(), cx, |_, cx| AccountPage::new(cx));
            page.update(&mut cx, |page, cx| {
                let account = AccountInfo {
                    can_upload_mods,
                    ..info("")
                };
                page.session
                    .update(cx, |session, cx| session.preview_signed_in(account, cx));
            });
            cx.run_until_parked();
            page.update(&mut cx, |page, cx| {
                let uploads = page.uploads.as_ref().expect("the uploads are listed");
                uploads.update(cx, |uploads, cx| {
                    *uploads = uploads::UploadsSection::with_uploads(files);
                    cx.notify();
                });
            });
            cx.run_until_parked();
            let button = cx.debug_bounds("manage-uploads");
            assert_eq!(button.is_some(), offered, "{can_upload_mods} {files}");
            if let Some(button) = button.filter(|_| files > 0) {
                cx.simulate_click(button.center(), Default::default());
                cx.run_until_parked();
                assert!(cx.debug_bounds("uploads-page").is_some());
            }
        }
    }

    #[gpui::test]
    fn the_account_comes_in_and_so_do_its_uploads_and_it_again(cx: &mut gpui::TestAppContext) {
        use crate::test_app::{at_rest, comes_in};
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = crate::test_app::open(dir.path(), cx, |_, cx| AccountPage::new(cx));
        let account = AccountInfo {
            can_upload_mods: true,
            ..info("")
        };
        cx.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| session.preview_signed_in(account, cx))
        });
        let near = |from: f32, expected: f32| {
            assert!((from - expected).abs() < 1., "{from}, not {expected}")
        };
        near(comes_in("manage-uploads", &mut cx), 8.);
        page.update(&mut cx, |page, cx| {
            let uploads = page.uploads.as_ref().unwrap();
            uploads.update(cx, |uploads, _| {
                *uploads = uploads::UploadsSection::with_uploads(1);
            });
            page.part = Part::Uploads;
            page.entrances += 1;
            cx.notify();
        });
        near(comes_in("uploads-page", &mut cx), 24.);
        page.update(&mut cx, |page, cx| page.back(cx));
        near(comes_in("manage-uploads", &mut cx), -24.);

        cx.update(|_, cx| cx.set_reduce_motion(true));
        let place = cx.debug_bounds("manage-uploads").unwrap().top();
        page.update(&mut cx, |page, cx| page.manage_uploads(cx));
        page.update(&mut cx, |page, cx| page.back(cx));
        assert_eq!(cx.debug_bounds("manage-uploads").unwrap().top(), place);
        at_rest(&mut cx);
    }

    #[gpui::test]
    fn the_last_of_many_uploads_can_be_scrolled_to(cx: &mut gpui::TestAppContext) {
        use gpui::{ScrollDelta, ScrollEvent, point, px, size};

        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = crate::test_app::open(dir.path(), cx, |_, cx| AccountPage::new(cx));
        // Learning that nobody is signed in drops the uploads.
        crate::test_app::wait_for(&mut cx, "the session", |cx| {
            page.read_with(cx, |page, cx| {
                !matches!(
                    page.session.read(cx).account(),
                    Loadable::Idle | Loadable::Loading
                )
            })
        });
        page.update(&mut cx, |page, cx| {
            page.uploads = Some(cx.new(|_| uploads::UploadsSection::with_uploads(20)));
            page.part = Part::Uploads;
            cx.notify();
        });
        let height = px(600.);
        cx.simulate_resize(size(px(1000.), height));
        cx.run_until_parked();
        assert!(cx.debug_bounds("upload-19").unwrap().bottom() > height);
        for _ in 0..30 {
            cx.simulate_event(ScrollEvent {
                position: point(px(500.), px(300.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
                ..Default::default()
            });
        }
        cx.run_until_parked();
        let last = cx.debug_bounds("upload-19").unwrap();
        assert!(last.top() > px(0.) && last.bottom() <= height, "{last:?}");
    }
}
