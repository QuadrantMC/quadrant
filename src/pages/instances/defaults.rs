//! The part of the Settings page about how every instance starts.

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, prelude::FluentBuilder as _,
};
use gpui_component::v_flex;
use quadrant_core::launcher::options::InstanceOptions;

use super::{
    options::{OptionsForm, Subject},
    performance::Performance,
    ui,
};
use crate::{i18n::t, instances::Group};

/// In the order that an entry has them in.
const GROUPS: [Group; 8] = [
    Group::Java,
    Group::Memory,
    Group::Graphics,
    Group::WhilePlaying,
    Group::Window,
    Group::Arguments,
    Group::Environment,
    Group::Commands,
];

/// Folded until it is asked for: few people change these, and they are many.
pub struct LauncherDefaults {
    form: Option<Entity<OptionsForm>>,
    is_open: bool,
    performance: Entity<Performance>,
}

impl LauncherDefaults {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            form: None,
            is_open: false,
            performance: cx.new(Performance::of_settings),
        }
    }

    /// The page is shown again. Meanwhile a program can have been moved.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.performance.update(cx, |it, cx| it.read(cx));
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        if self.form.is_none() {
            let form = cx.new(|cx| {
                OptionsForm::new(Subject::Settings, InstanceOptions::default(), window, cx)
            });
            cx.observe(&form, |_, _, cx| cx.notify()).detach();
            self.form = Some(form);
        }
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle(window, cx);
        self.performance.update(cx, |it, cx| it.toggle(cx));
    }
}

impl Render for LauncherDefaults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, hint) = (t("launcherDefaults"), t("launcherDefaultsHint"));
        let fold = ui::fold("launcher-defaults", title, hint, self.is_open)
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)));
        let form = self.form.as_ref().filter(|_| self.is_open);
        let groups = form.map(|form| {
            form.update(cx, |form, cx| {
                GROUPS.map(|group| form.section(group, window, cx))
            })
        });
        v_flex()
            .my_4()
            .gap_4()
            .child(fold)
            .when_some(groups, |this, groups| this.children(groups))
            .child(self.performance.clone())
    }
}
