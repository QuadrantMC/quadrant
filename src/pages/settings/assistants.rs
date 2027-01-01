//! The part of the Settings page about AI assistants: a switch for each that
//! was found. Their own files say whether it is on, so it is read from there
//! every time the page is shown.

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _,
};
use quadrant_host::assistants::{Access, Assistant, Assistants};

use crate::{
    assistants::AssistantSetup,
    backend::Backend,
    i18n::{describe, t},
    pages::setting_rows::{self, Row},
    snackbar::{self, SnackbarKind},
    widgets,
};

/// What is known of one: its access, or why that can't be told.
type Known = (Assistant, Result<Access, String>);

fn known(assistants: &Assistants, assistant: Assistant) -> Known {
    let access = assistants.access(assistant);
    (assistant, access.map_err(|error| format!("{error:#}")))
}

pub struct AssistantSwitches {
    known: Vec<Known>,
    /// The ones whose file is being changed.
    changing: Vec<Assistant>,
}

impl AssistantSwitches {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            known: Vec::new(),
            changing: Vec::new(),
        };
        this.reload(cx);
        this
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(AssistantSetup(assistants)) = AssistantSetup::global(cx).cloned() else {
            return;
        };
        let task = Backend::global(cx).run(cx, |_| async move {
            Ok(Assistant::ALL.map(|each| known(&assistants, each)))
        });
        cx.spawn(async move |this, cx| {
            let Ok(known) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.known = known.into();
                cx.notify();
            });
        })
        .detach();
    }

    fn set(&mut self, assistant: Assistant, on: bool, cx: &mut Context<Self>) {
        let Some(AssistantSetup(assistants)) = AssistantSetup::global(cx).cloned() else {
            return;
        };
        if self.changing.contains(&assistant) {
            return;
        }
        self.changing.push(assistant);
        let task = Backend::global(cx).run(cx, move |_| async move {
            let result = assistants.set(assistant, on);
            Ok((result, known(&assistants, assistant)))
        });
        cx.spawn(async move |this, cx| {
            let Ok((result, now)) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.changing.retain(|each| *each != assistant);
                // At once, so that the next press goes by what it is now.
                if let Some(known) = this.known.iter_mut().find(|(each, _)| *each == assistant) {
                    *known = now;
                }
                if let Err(error) = result {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// None before they are read, and in a run that has no assistants.
    pub fn rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        if self.known.is_empty() {
            return Vec::new();
        }
        let hint = t("assistantsHint");
        let about = Row::new([hint.clone()], widgets::note(hint).py_2());
        let each = self.known.iter().map(|known| Self::row(known, cx));
        std::iter::once(about).chain(each).collect()
    }

    fn row((assistant, access): &Known, cx: &mut Context<Self>) -> Row {
        let assistant = *assistant;
        let label = SharedString::from(assistant.title());
        let (hint, on) = match access {
            Ok(Access::NotFound) => (Some(t("assistantNotFound")), None),
            Ok(Access::Off) => (None, Some(false)),
            Ok(Access::On(_)) => (None, Some(true)),
            Err(why) => (Some(why.clone().into()), None),
        };
        let switch = on.map(|on| {
            setting_rows::switch(assistant.id(), label.clone(), on)
                .on_click(cx.listener(move |this, _, _, cx| this.set(assistant, !on, cx)))
        });
        let row = setting_rows::row(
            label.clone(),
            hint.map(setting_rows::hint),
            gpui::div().children(switch),
        )
        .debug_selector(move || format!("assistant-{}", assistant.id()));
        Row::new([label], row).also(["MCP".into()])
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{pages::settings::SettingsPage, test_app};
    use gpui::TestAppContext;

    #[gpui::test]
    fn an_assistant_that_was_found_is_turned_on_and_off(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join(".codex")).unwrap();
        let server = vec!["quadrantmc".to_string(), "mcp".into(), "serve".into()];
        let assistants = Assistants::in_home(&home, server.clone());
        let setup = AssistantSetup(assistants.clone());
        let (page, mut cx) = test_app::open(dir.path(), cx, move |window, cx| {
            cx.set_global(setup);
            SettingsPage::new(window, cx)
        });
        test_app::wait_for(&mut cx, "the assistants", |cx| {
            cx.debug_bounds("codex").is_some()
        });
        assert!(cx.debug_bounds("assistant-claude").is_some());
        assert!(cx.debug_bounds("claude").is_none());
        // The section alone, all of which fits the window.
        page.update_in(&mut cx, |page, window, cx| page.focus_search(window, cx));
        cx.simulate_input("mcp");
        test_app::at_rest(&mut cx);
        assert!(cx.debug_bounds("go-system").is_none());
        for access in [Access::On(server), Access::Off] {
            test_app::click(&mut cx, "codex");
            test_app::wait_for(&mut cx, "the change", |_| {
                assistants.access(Assistant::Codex).unwrap() == access
            });
        }
    }

    #[gpui::test]
    fn a_sandbox_leaves_the_assistants_alone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, SettingsPage::new);
        test_app::wait_for(&mut cx, "the settings", |cx| {
            cx.debug_bounds("go-system").is_some()
        });
        assert!(cx.debug_bounds("go-assistants").is_none());
    }
}
