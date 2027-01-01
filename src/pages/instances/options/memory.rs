//! How much memory the game gets, up to what the computer has: dragged in steps,
//! or typed to the megabyte, which counts once the field is left or on Enter. An
//! empty field is automatic.

use gpui::{
    App, AppContext as _, Context, Div, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, Styled as _, Subscription, Window,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    input::{Input, InputEvent, InputState},
    slider::{Slider, SliderEvent, SliderState},
    v_flex,
};
use quadrant_core::launcher::platform::{suggested_memory, total_memory};

use super::{OptionsForm, show};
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

/// One of the two amounts, as it is dragged and as it is typed.
struct Control {
    slider: Entity<SliderState>,
    field: Entity<InputState>,
    _events: [Subscription; 2],
}

pub struct Memory {
    max: Control,
    /// All the way to the left, Java decides.
    min: Control,
}

impl Control {
    fn new(is_max: bool, window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let (least, automatic) = match is_max {
            true => (LEAST, suggested_memory(total_memory())),
            false => (0, 0),
        };
        let slider = cx.new(|_| {
            SliderState::new()
                .min(least as f32)
                .max(most() as f32)
                .step(STEP as f32)
        });
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(automatic.to_string()));
        let dragged = cx.subscribe_in(
            &slider,
            window,
            move |form: &mut OptionsForm, _, event: &SliderEvent, window, cx| match event {
                SliderEvent::Change(value) => {
                    let value = value.start() as u64;
                    form.memory.control(is_max).show_typed(value, window, cx);
                    cx.notify();
                }
                // Not each step of a drag has to be saved.
                SliderEvent::Release(value) => {
                    let value = value.start() as u64;
                    form.memory_picked(is_max, (value > 0).then_some(value), window, cx);
                }
            },
        );
        let typed = cx.subscribe_in(
            &field,
            window,
            move |form: &mut OptionsForm, _, event: &InputEvent, window, cx| {
                // Half a number would already lower the other one.
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    form.memory_typed(is_max, window, cx);
                }
            },
        );
        Self {
            slider,
            field,
            _events: [dragged, typed],
        }
    }

    fn show_typed(&self, value: u64, window: &mut Window, cx: &mut App) {
        let text = match value {
            0 => String::new(),
            value => value.to_string(),
        };
        show(&self.field, &text, window, cx);
    }
}

impl Memory {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        Self {
            max: Control::new(true, window, cx),
            min: Control::new(false, window, cx),
        }
    }

    fn control(&self, is_max: bool) -> &Control {
        if is_max { &self.max } else { &self.min }
    }

    /// Whether a number may be half typed.
    pub(super) fn is_typed_in(&self, window: &Window, cx: &App) -> bool {
        [&self.max, &self.min]
            .iter()
            .any(|control| control.field.focus_handle(cx).is_focused(window))
    }
}

/// What `text` asks for, in MB, as near as there is: at least `least`, and 0 for
/// automatic. `None` if it isn't a number.
fn typed(text: &str, least: u64, most: u64) -> Option<u64> {
    let digits: String = text.chars().filter(|each| !each.is_whitespace()).collect();
    if digits.is_empty() {
        return Some(0);
    }
    let megabytes: u64 = digits.parse().ok()?;
    Some(match megabytes {
        0 => 0,
        megabytes => megabytes.clamp(least, most),
    })
}

impl OptionsForm {
    pub(super) fn fill_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (max, min) = (self.own.max_memory, self.own.min_memory.unwrap_or(0));
        let dragged_max = max.unwrap_or_else(|| suggested_memory(total_memory()));
        for (control, dragged, typed) in [
            (&self.memory.max, dragged_max, max.unwrap_or(0)),
            (&self.memory.min, min, min),
        ] {
            control.slider.update(cx, |slider, cx| {
                slider.set_value(dragged as f32, window, cx);
            });
            control.show_typed(typed, window, cx);
        }
    }

    fn memory_typed(&mut self, is_max: bool, window: &mut Window, cx: &mut Context<Self>) {
        // It follows the settings again, and the field is gone.
        if !self.has_own(Group::Memory) {
            return;
        }
        let text = self.memory.control(is_max).field.read(cx).value();
        let least = if is_max { LEAST } else { STEP };
        match typed(&text, least, most()) {
            // Without a number an instance would follow the settings.
            Some(0) if is_max && self.style() == ui::Style::Cards => self.fill_memory(window, cx),
            Some(value) => {
                self.memory_picked(is_max, (value > 0).then_some(value), window, cx);
            }
            None => self.fill_memory(window, cx),
        }
    }

    /// The other of the two gives way, since Java can't start with more than
    /// it may have.
    fn memory_picked(
        &mut self,
        is_max: bool,
        value: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(
            Group::Memory,
            |options| {
                let other = match is_max {
                    true => {
                        options.max_memory = value;
                        &mut options.min_memory
                    }
                    false => {
                        options.min_memory = value;
                        &mut options.max_memory
                    }
                };
                if let (Some(other), Some(value)) = (other, value) {
                    *other = match is_max {
                        true => value.min(*other),
                        false => value.max(*other),
                    };
                }
            },
            cx,
        );
        self.fill_memory(window, cx);
    }

    pub(super) fn render_memory(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::palette();
        let style = self.style();
        let value = |control: &Control| control.slider.read(cx).value().start() as u64;
        let (shown_max, shown_min) = (value(&self.memory.max), value(&self.memory.min));
        // While it is dragged it is no longer automatic.
        let is_automatic =
            self.own.max_memory.is_none() && shown_max == suggested_memory(total_memory());
        let max_label = summary((!is_automatic).then_some(shown_max));
        let min_label = match shown_min {
            0 => t("memoryAtStartAutomatic"),
            min => t_with("memoryAtStart", &[("amount", &amount(min))]),
        };
        let field = |name: &'static str, label: &SharedString, control: &Control| {
            let unit = gpui::div().text_color(p.text_muted).child("MB");
            let field = Input::new(&control.field)
                .aria_label(label.clone())
                .appearance(false)
                .suffix(unit)
                .h_9()
                .text_sm()
                .rounded(theme::radius_pill());
            gpui::div()
                .debug_selector(move || name.into())
                .flex_none()
                .w(rems(7.))
                .child(theme::field(field))
        };
        let slider = |name: &'static str, label: &SharedString, control: &Control| {
            let slider = Slider::new(&control.slider)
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
                .max_w_full()
                .flex_wrap()
                .gap_3()
                .children(reset)
                .child(field("memory-max-typed", &max_label, &self.memory.max))
                .child(setting_rows::wide(max));
            let max = v_flex()
                .child(style.row(t("optionsMemory"), Some(about), max))
                .when(is_much, |this| {
                    this.child(widgets::note(t("memoryMuch")).pb_2())
                });
            let min = h_flex()
                .max_w_full()
                .flex_wrap()
                .gap_3()
                .child(field("memory-min-typed", &min_label, &self.memory.min))
                .child(setting_rows::wide(slider(
                    "memory-min",
                    &min_label,
                    &self.memory.min,
                )));
            let min = style.row(min_label, None, min);
            return style.stack([max, min].map(Div::into_any_element));
        }
        let total = total.map(widgets::hint);
        let beside = |slider: Div, field: Div| {
            h_flex()
                .gap_3()
                .child(slider.flex_1().min_w_0())
                .child(field)
        };
        let max = v_flex()
            .child(ui::field(
                max_label.clone(),
                beside(
                    slider("memory-max", &max_label, &self.memory.max),
                    field("memory-max-typed", &max_label, &self.memory.max),
                ),
            ))
            .when(is_much, |this| this.child(widgets::note(t("memoryMuch"))));
        let min = beside(
            slider("memory-min", &min_label, &self.memory.min),
            field("memory-min-typed", &min_label, &self.memory.min),
        );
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

    #[test]
    fn what_is_typed_is_as_near_as_there_is() {
        for (text, megabytes) in [
            ("5000", Some(5000)),
            (" 16 384 ", Some(16384)),
            ("8", Some(512)),
            ("999999", Some(32768)),
            ("0", Some(0)),
            ("", Some(0)),
            ("-4", None),
            ("much", None),
        ] {
            assert_eq!(typed(text, 512, 32768), megabytes, "{text}");
        }
    }
}
