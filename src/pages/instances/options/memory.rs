//! How much memory the game gets, up to what the computer has.

use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, Subscription, Window,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    h_flex,
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use quadrant_core::launcher::platform::{suggested_memory, total_memory};

use super::OptionsForm;
use crate::{
    i18n::{t, t_with},
    instances::Group,
    pages::{instances::ui, setting_rows},
    theme::{self, Tone},
    widgets,
};

/// In MB, as all of these.
const STEP: u64 = 256;
const LEAST: u64 = 512;

/// The most there is to give.
fn most() -> u64 {
    let total = total_memory().unwrap_or(16 * 1024);
    (total / STEP * STEP).max(LEAST + STEP)
}

/// "4 GB", "2.5 GB", "512 MB"
fn amount(megabytes: u64) -> String {
    if megabytes < 1024 {
        return format!("{megabytes} MB");
    }
    let gigabytes = megabytes as f64 / 1024.;
    let text = format!("{gigabytes:.2}");
    format!("{} GB", text.trim_end_matches('0').trim_end_matches('.'))
}

pub fn summary(max: Option<u64>) -> SharedString {
    match max {
        Some(max) => t_with("memoryUpTo", &[("amount", &amount(max))]),
        None => {
            let suggested = amount(suggested_memory(total_memory()));
            t_with("memoryAutomatic", &[("amount", &suggested)])
        }
    }
}

pub struct Memory {
    max: Entity<SliderState>,
    /// All the way to the left, Java decides.
    min: Entity<SliderState>,
    _events: [Subscription; 2],
}

impl Memory {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let mut slider = |min: u64| {
            let state = cx.new(|_| {
                SliderState::new()
                    .min(min as f32)
                    .max(most() as f32)
                    .step(STEP as f32)
            });
            let events = cx.subscribe_in(
                &state,
                window,
                move |form: &mut OptionsForm, _, event: &SliderEvent, window, cx| match event {
                    SliderEvent::Change(_) => cx.notify(),
                    // Not each step of a drag has to be saved.
                    SliderEvent::Release(value) => {
                        let value = value.start() as u64;
                        form.memory_picked(min == LEAST, value, window, cx);
                    }
                },
            );
            (state, events)
        };
        let ((max, max_events), (min, min_events)) = (slider(LEAST), slider(0));
        Self {
            max,
            min,
            _events: [max_events, min_events],
        }
    }
}

impl OptionsForm {
    pub(super) fn fill_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let max = self.own.max_memory;
        let max = max.unwrap_or_else(|| suggested_memory(total_memory()));
        let min = self.own.min_memory.unwrap_or(0);
        for (slider, value) in [(&self.memory.max, max), (&self.memory.min, min)] {
            slider.update(cx, |slider, cx| {
                slider.set_value(value as f32, window, cx);
            });
        }
    }

    /// The other of the two gives way, since Java can't start with more than
    /// it may have.
    fn memory_picked(
        &mut self,
        is_max: bool,
        value: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(
            Group::Memory,
            |options| {
                if is_max {
                    options.max_memory = Some(value);
                    options.min_memory = options.min_memory.map(|min| min.min(value));
                } else {
                    options.min_memory = (value > 0).then_some(value);
                    options.max_memory = options.max_memory.map(|max| max.max(value));
                }
            },
            cx,
        );
        self.fill_memory(window, cx);
    }

    pub(super) fn render_memory(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::palette();
        let style = self.style();
        let value = |slider: &Entity<SliderState>| slider.read(cx).value().start() as u64;
        let (shown_max, shown_min) = (value(&self.memory.max), value(&self.memory.min));
        // While it is dragged it is no longer automatic.
        let is_automatic = self.own.max_memory.is_none()
            && shown_max == suggested_memory(total_memory()) / STEP * STEP;
        let max_label = summary((!is_automatic).then_some(shown_max));
        let min_label = match shown_min {
            0 => t("memoryAtStartAutomatic"),
            min => t_with("memoryAtStart", &[("amount", &amount(min))]),
        };
        let slider = |name: &'static str, label: &SharedString, state: &Entity<SliderState>| {
            let slider = Slider::new(state)
                .accessibility_label(label.clone())
                .bg(p.primary)
                .text_color(p.text_soft);
            gpui::div()
                .debug_selector(move || name.into())
                .px_2()
                .py_1()
                .child(slider)
        };
        let can_reset = style == ui::Style::Settings && self.own.max_memory.is_some();
        let reset = can_reset.then(|| {
            let label = t("automatic");
            setting_rows::button("memory-automatic", Tone::Control, label, cx)
                .debug_selector(|| "memory-automatic".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.change(Group::Memory, |options| options.max_memory = None, cx);
                    this.fill_memory(window, cx);
                }))
        });
        let total = total_memory();
        let is_much = total.is_some_and(|total| shown_max > total / 4 * 3);
        // Not to the last megabyte, some of which the system keeps to itself.
        let whole = |total: u64| amount((total + 512) / 1024 * 1024);
        let total = total.filter(|total| *total >= 1024).map(whole);
        let total = total.map(|total| t_with("memoryTotal", &[("amount", &total)]));
        if style == ui::Style::Settings {
            let about = v_flex()
                .max_w_full()
                .debug_selector(|| "memory-about".into())
                .child(style.hint(max_label.clone()))
                .children(total.map(|total| style.hint(total)));
            let max = slider("memory-max", &max_label, &self.memory.max);
            let max = h_flex()
                .gap_3()
                .children(reset)
                .child(setting_rows::wide(max));
            let max = v_flex()
                .child(style.row(t("optionsMemory"), Some(about), max))
                .when(is_much, |this| {
                    this.child(widgets::note(t("memoryMuch")).pb_2())
                });
            let min = setting_rows::wide(slider("memory-min", &min_label, &self.memory.min));
            let min = style.row(min_label, None, min);
            return style.stack([max, min].map(Div::into_any_element));
        }
        let total = total.map(widgets::hint);
        let max = v_flex()
            .child(ui::field(
                max_label.clone(),
                slider("memory-max", &max_label, &self.memory.max),
            ))
            .when(is_much, |this| this.child(widgets::note(t("memoryMuch"))));
        let min = slider("memory-min", &min_label, &self.memory.min);
        v_flex()
            .gap_4()
            .child(max)
            .child(ui::field(min_label.clone(), min))
            .children(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_as_short_as_they_can_be() {
        for (megabytes, text) in [
            (512, "512 MB"),
            (1024, "1 GB"),
            (2560, "2.5 GB"),
            (10240, "10 GB"),
            (1280, "1.25 GB"),
        ] {
            assert_eq!(amount(megabytes), text);
        }
    }
}
