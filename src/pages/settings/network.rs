//! The part of the Settings page about the way to the internet.
//!
//! The system's proxy and none are saved as they are picked. One's own waits
//! for its address, so it is only saved with the button.

use gpui::{
    AnyWindowHandle, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{
    proxy::{OwnProxy, ProxyChoice},
    settings::PROXY,
};

use crate::{
    backend::Backend,
    i18n::{describe, t},
    pages::setting_rows,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Choice, Picker},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    System,
    None,
    Own,
}

impl Kind {
    fn of(choice: &ProxyChoice) -> Self {
        match choice {
            ProxyChoice::System => Self::System,
            ProxyChoice::None => Self::None,
            ProxyChoice::Own(_) => Self::Own,
        }
    }
}

pub struct Network {
    /// `None` until it is read.
    saved: Option<ProxyChoice>,
    kind: Picker<Kind>,
    /// What the picker says, which counts for one's own once it is saved.
    shown: Kind,
    address: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    is_saving: bool,
    problem: Option<SharedString>,
    /// Whose the fields are.
    window: AnyWindowHandle,
}

impl Network {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let kinds = vec![
            Choice::translated("proxySystem", Kind::System),
            Choice::translated("proxyNone", Kind::None),
            Choice::translated("proxyOwn", Kind::Own),
        ];
        let pick = move |kind, cx: &mut gpui::App| {
            let _ = this.update(cx, |this, cx| this.pick(kind, cx));
        };
        let kind = Picker::new(kinds, &Kind::System, pick, window, cx);
        let mut this = Self {
            saved: None,
            kind,
            shown: Kind::System,
            address: cx
                .new(|cx| InputState::new(window, cx).placeholder("socks5://proxy.example:1080")),
            user: cx.new(|cx| InputState::new(window, cx)),
            password: cx.new(|cx| InputState::new(window, cx).masked(true)),
            is_saving: false,
            problem: None,
            window: window.window_handle(),
        };
        this.reload(cx);
        this
    }

    /// Reads which proxy is set. What the user has begun to type stays while
    /// that is the same.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.setting(&PROXY) });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| match result {
                    Ok(saved) if this.saved.as_ref() != Some(&saved) => {
                        this.fill(saved, window, cx)
                    }
                    Ok(_) => {}
                    Err(error) => log::warn!("Couldn't read the proxy: {error:#}"),
                })
            });
        })
        .detach();
    }

    fn fill(&mut self, saved: ProxyChoice, window: &mut Window, cx: &mut Context<Self>) {
        let (address, user) = match &saved {
            ProxyChoice::Own(own) => {
                let address = OwnProxy {
                    user: None,
                    ..own.clone()
                };
                (address.to_string(), own.user.clone().unwrap_or_default())
            }
            _ => Default::default(),
        };
        for (field, text) in [
            (&self.address, address),
            (&self.user, user),
            (&self.password, String::new()),
        ] {
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        }
        let is_kept = matches!(&saved, ProxyChoice::Own(own) if own.user.is_some());
        let placeholder = is_kept.then(|| t("proxyPasswordKept"));
        self.password.update(cx, |field, cx| {
            field.set_placeholder(placeholder.unwrap_or_default(), window, cx)
        });
        self.shown = Kind::of(&saved);
        self.kind.select(&self.shown, window, cx);
        self.saved = Some(saved);
        self.problem = None;
        cx.notify();
    }

    fn pick(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.shown = kind;
        self.problem = None;
        match kind {
            Kind::System => self.save(ProxyChoice::System, None, cx),
            Kind::None => self.save(ProxyChoice::None, None, cx),
            Kind::Own => {}
        }
        cx.notify();
    }

    fn save_own(&mut self, cx: &mut Context<Self>) {
        let read = |field: &Entity<InputState>| field.read(cx).value().to_string();
        let (user, password) = (read(&self.user), read(&self.password));
        match OwnProxy::parse(&read(&self.address)) {
            Ok(mut own) => {
                if !user.trim().is_empty() {
                    own.user = Some(user.trim().to_string());
                }
                // Without a new one the host keeps the one it has for this proxy.
                let password = (!password.is_empty()).then_some(password);
                self.save(ProxyChoice::Own(own), password, cx);
            }
            Err(error) => {
                self.problem = Some(describe(error));
                cx.notify();
            }
        }
    }

    fn save(&mut self, choice: ProxyChoice, password: Option<String>, cx: &mut Context<Self>) {
        self.is_saving = true;
        self.problem = None;
        let wanted = choice.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            tokio::task::spawn_blocking(move || host.set_proxy(choice, password.as_deref())).await?
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.is_saving = false;
                match result {
                    Ok(()) => {
                        this.saved = Some(wanted);
                        snackbar::show(cx, SnackbarKind::Success, t("proxySaved"));
                    }
                    Err(error) => this.problem = Some(describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The fields for one's own proxy.
    fn render_own(&self, cx: &mut Context<Self>) -> Div {
        let save = widgets::pill_button("save-proxy", Tone::Positive, t("proxySave"), None, cx)
            .debug_selector(|| "save-proxy".into())
            .loading(self.is_saving)
            .on_click(cx.listener(|this, _, _, cx| this.save_own(cx)));
        v_flex()
            .gap_4()
            .max_w(rems(20.))
            .child(text_field("proxyAddress", &self.address))
            .child(text_field("proxyUser", &self.user))
            .child(text_field("proxyPassword", &self.password))
            .child(div().flex().child(save))
    }
}

/// A text field under its label, the string `label`, which is also what tests
/// call it.
fn text_field(label: &'static str, state: &Entity<InputState>) -> Div {
    let name = t(label);
    v_flex()
        .debug_selector(move || label.into())
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(name.clone()))
        .child(theme::field(
            Input::new(state)
                .aria_label(name)
                .appearance(false)
                .h_10()
                .rounded(theme::radius_pill()),
        ))
}

impl Render for Network {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own = (self.shown == Kind::Own).then(|| self.render_own(cx));
        let problem = self
            .problem
            .clone()
            .map(|problem| widgets::note(problem).max_w(rems(40.)));
        let picker = setting_rows::picker("proxy", &self.kind);
        let hint = setting_rows::hint(t("proxyHint"));
        let has_more = own.is_some() || problem.is_some();
        v_flex()
            .debug_selector(|| "network".into())
            .when(self.saved.is_none(), |this| this.opacity(0.5))
            .child(setting_rows::row(t("proxy"), Some(hint), picker))
            .when(has_more, |this| {
                this.child(setting_rows::below().children(own).children(problem))
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_app;

    fn open(
        dir: &std::path::Path,
        cx: &mut TestAppContext,
    ) -> (Entity<Network>, VisualTestContext) {
        let (network, mut cx) = test_app::open(dir, cx, Network::new);
        test_app::wait_for(&mut cx, "the proxy", |cx| {
            network.read_with(cx, |network, _| network.saved.is_some())
        });
        (network, cx)
    }

    fn saved(cx: &mut VisualTestContext) -> ProxyChoice {
        let host = cx.update(|_, cx| Backend::global(cx).host());
        host.setting(&PROXY).unwrap()
    }

    /// Types what the user would and presses the button.
    fn enter(network: &Entity<Network>, [address, user]: [&str; 2], cx: &mut VisualTestContext) {
        network.update_in(cx, |network, window, cx| {
            network.pick(Kind::Own, cx);
            for (field, text) in [(&network.address, address), (&network.user, user)] {
                field.update(cx, |field, cx| {
                    field.set_value(text.to_string(), window, cx)
                });
            }
        });
        cx.run_until_parked();
        let button = cx.debug_bounds("save-proxy").expect("the button").center();
        cx.simulate_click(button, Modifiers::default());
    }

    #[gpui::test]
    fn an_own_proxy_counts_once_it_is_saved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (network, mut cx) = open(dir.path(), cx);
        assert!(cx.debug_bounds("proxyAddress").is_none());

        enter(&network, ["ftp://nowhere", ""], &mut cx);
        cx.run_until_parked();
        assert!(network.read_with(&cx, |network, _| network.problem.is_some()));
        assert_eq!(saved(&mut cx), ProxyChoice::System);

        enter(&network, ["socks5://127.0.0.1:1", "alex"], &mut cx);
        let own = ProxyChoice::Own(OwnProxy::parse("socks5://alex@127.0.0.1:1").unwrap());
        test_app::wait_for(&mut cx, "the proxy to be saved", |cx| saved(cx) == own);

        // The setting is one of the whole process.
        network.update(&mut cx, |network, cx| network.pick(Kind::System, cx));
        test_app::wait_for(&mut cx, "the system's again", |cx| {
            saved(cx) == ProxyChoice::System
                && network.read_with(cx, |network, _| !network.is_saving)
        });
    }

    #[gpui::test]
    fn a_proxy_set_elsewhere_shows_and_typing_stays(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (network, mut cx) = open(dir.path(), cx);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        // As `quadrantmc settings set` does, which changes no other process.
        let own = ProxyChoice::Own(OwnProxy::parse("http://alex@127.0.0.1:3128").unwrap());
        host.change_settings(|values| PROXY.write(values, own))
            .unwrap();
        network.update(&mut cx, |network, cx| network.reload(cx));
        let fields = |cx: &mut VisualTestContext| {
            network.read_with(cx, |network, cx| {
                [&network.address, &network.user].map(|field| field.read(cx).value().to_string())
            })
        };
        test_app::wait_for(&mut cx, "the other proxy", |cx| {
            fields(cx) == ["http://127.0.0.1:3128", "alex"]
        });

        network.update_in(&mut cx, |network, window, cx| {
            network.address.update(cx, |field, cx| {
                field.set_value("http://127.0.0.1:8", window, cx)
            });
            network.reload(cx);
        });
        test_app::at_rest(&mut cx);
        assert_eq!(fields(&mut cx)[0], "http://127.0.0.1:8");
    }
}
