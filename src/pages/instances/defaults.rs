//! The part of the Settings page about how every instance starts.

use gpui::{
    AppContext as _, Context, Div, Entity, FontWeight, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_component::v_flex;
use quadrant_core::launcher::options::InstanceOptions;

use super::{
    options::{OptionsForm, Subject, title},
    performance::Performance,
};
use crate::{
    i18n::t,
    instances::Group,
    pages::setting_rows::{self, Row},
    while_playing,
};

/// In the order that an entry has them in.
const GROUPS: [Group; 5] = [
    Group::Java,
    Group::Memory,
    Group::Graphics,
    Group::WhilePlaying,
    Group::Window,
];

/// What is typed, which few people do. It is folded until it is asked for.
const TYPED: [Group; 3] = [Group::Arguments, Group::Environment, Group::Commands];

pub struct LauncherDefaults {
    /// Made as it is first drawn, since a hidden launcher reads nothing.
    form: Option<Entity<OptionsForm>>,
    /// Whether what is typed is folded out.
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

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, cx: &mut Context<Self>) {
        self.toggle(cx);
        self.performance.update(cx, |it, cx| it.toggle(cx));
    }

    pub fn rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let form = match &self.form {
            Some(form) => form.clone(),
            None => {
                let (subject, own) = (Subject::Settings, InstanceOptions::default());
                let form = cx.new(|cx| OptionsForm::new(subject, own, window, cx));
                cx.observe(&form, |_, _, cx| cx.notify()).detach();
                self.form.insert(form).clone()
            }
        };
        let mut rows: Vec<_> = form.update(cx, |form, cx| {
            let rows = GROUPS.into_iter().filter_map(|group| {
                let body = form.body(group, window, cx)?;
                Some(Row::new(words(group), body))
            });
            rows.collect()
        });
        rows.push(self.render_typed(&form, window, cx));
        // What is in the Flatpak can't reach a profiler.
        if !while_playing::is_flatpak() {
            let words = [t("profilers"), "VisualVM JProfiler".into()];
            rows.push(Row::new(words, self.performance.clone()));
        }
        rows
    }

    fn render_typed(
        &self,
        form: &Entity<OptionsForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let name = t("settingsTyped");
        let hint = SharedString::default();
        let fold = setting_rows::fold("launcher-defaults", name.clone(), hint, self.is_open)
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let groups = self.is_open.then(|| {
            let groups = form.update(cx, |form, cx| {
                TYPED.map(|group| titled(t(title(group)), form.body(group, window, cx)))
            });
            setting_rows::below().gap_6().children(groups)
        });
        let words = TYPED.into_iter().flat_map(words).chain([name]);
        Row::new(words, v_flex().child(fold).children(groups))
    }
}

fn titled(title: SharedString, body: Option<Div>) -> Div {
    let title = div().font_weight(FontWeight::BOLD).child(title);
    v_flex().gap_3().child(title).children(body)
}

/// What the choices of `group` are called.
fn words(group: Group) -> Vec<SharedString> {
    let more: &[&str] = match group {
        Group::Java => &["settingsJavaVersion", "settingsJavaProvider"],
        Group::Graphics => &["graphicsCard", "zinkHint"],
        Group::WhilePlaying => &["openLogOnStart"],
        Group::Window => &["windowShape", "windowSides"],
        Group::Memory => &["memoryAtStartAutomatic"],
        Group::Arguments => &["jvmArguments", "gameArguments"],
        Group::Commands => &["preLaunchCommand", "wrapperCommand", "postExitCommand"],
        _ => &[],
    };
    let zink = (group == Group::Graphics).then(|| "Zink".into());
    let more = more.iter().map(|key| t(key));
    [t(title(group))]
        .into_iter()
        .chain(more)
        .chain(zink)
        .collect()
}

#[cfg(test)]
impl gpui::Render for LauncherDefaults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        setting_rows::stack(self.rows(window, cx).into_iter().map(|row| row.element))
    }
}
