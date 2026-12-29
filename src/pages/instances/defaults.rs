//! The part of the Settings page about how every instance starts.

use gpui::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::launcher::options::InstanceOptions;

use super::{
    options::{OptionsForm, Subject},
    ui,
};
use crate::{
    i18n::t,
    instances::Group,
    theme::{self, Colors},
    widgets,
};

const GROUPS: [Group; 7] = [
    Group::Java,
    Group::Memory,
    Group::Window,
    Group::Graphics,
    Group::Arguments,
    Group::Environment,
    Group::Commands,
];

/// Folded until it is asked for: few people change these, and they are many.
#[derive(Default)]
pub struct LauncherDefaults {
    form: Option<Entity<OptionsForm>>,
    is_open: bool,
}

impl LauncherDefaults {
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
}

impl Render for LauncherDefaults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let label = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(t("launcherDefaults")),
            )
            .child(ui::hint(t("launcherDefaultsHint")));
        let fold = h_flex()
            .id("launcher-defaults")
            .debug_selector(|| "launcher-defaults".into())
            .w_full()
            .gap_4()
            .p_5()
            .rounded(theme::radius_card())
            .cursor_pointer();
        let fold = widgets::glow(fold, Colors::new(p.surface, p.control, p.text))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .child(label)
            .child(widgets::fold_arrow("fold", self.is_open, rems(1.5)));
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
    }
}
