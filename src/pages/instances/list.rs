//! Every instance as a card, in as many columns as fit.

use chrono::{DateTime, Local, Utc};
use gpui::accesskit::Role;
use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::launcher::instance::Instance;
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{InstancesPage, create, menu};
use crate::{
    assets::MdIcon,
    i18n::{t, t_count, t_with},
    instances::{
        Target,
        play::{self, progress_line, running_line},
    },
    loadable::Loadable,
    pages::{mod_grid::auto_fill_columns, pack_ui::muted},
    theme::{self, Colors, Tone},
    widgets,
};

const GAP: Pixels = px(16.);

fn columns(width: Pixels) -> usize {
    auto_fill_columns(width, rems(18.).to_pixels(theme::rem()), GAP)
}

impl InstancesPage {
    pub(super) fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let instances = self.instances.read(cx);
        let content = match instances.list() {
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("progress"))
                .into_any_element(),
            Loadable::Failed(error) => widgets::warning_box(error.clone()).into_any_element(),
            Loadable::Ready(list) if list.instances.is_empty() && list.unreadable.is_empty() => {
                empty(cx).into_any_element()
            }
            Loadable::Ready(list) => {
                let list = list.clone();
                let unreadable = (!list.unreadable.is_empty()).then(|| {
                    let ids = list.unreadable.join(", ");
                    widgets::warning_box(t_with("instancesUnreadable", &[("names", &ids)]))
                });
                let width = self.width.width();
                let grid = div()
                    .grid()
                    .grid_cols(columns(width) as u16)
                    .gap(GAP)
                    .children(list.instances.iter().map(|info| card(info, cx)));
                v_flex()
                    .gap_4()
                    .child(toolbar(list.instances.len(), cx))
                    .children(unreadable)
                    .child(
                        div()
                            .relative()
                            .child(self.width.element(cx.entity_id(), columns))
                            .child(grid),
                    )
                    .into_any_element()
            }
        };
        div().px_6().py_4().child(content)
    }
}

fn create_button(cx: &App) -> widgets::Button {
    let label = t("createInstance");
    widgets::pill_button(
        "create-instance",
        Tone::Positive,
        label,
        Some(MdIcon::Add),
        cx,
    )
    .debug_selector(|| "create-instance".into())
    .on_click(|_, window, cx| create::open(window, cx))
}

fn toolbar(count: usize, cx: &App) -> impl IntoElement {
    h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap_3()
        .child(muted(t_count("instanceCount", count, &[])))
        .child(create_button(cx))
}

fn empty(cx: &App) -> impl IntoElement {
    widgets::panel().child(
        widgets::empty_state(
            MdIcon::SportsEsports,
            t("noInstances"),
            t("noInstancesHint"),
        )
        .child(div().mt_5().child(create_button(cx))),
    )
}

/// "Fabric · 1.21.1"
pub fn facts(instance: &Instance) -> SharedString {
    let loader = instance.loader.as_ref();
    let loader = loader.map_or_else(|| t("vanilla"), |loader| loader.kind.to_string().into());
    format!("{loader} · {}", instance.minecraft_version).into()
}

/// When the instance was played, in days, since the hour hardly matters.
pub fn last_played(at: Option<DateTime<Utc>>) -> SharedString {
    let Some(at) = at else {
        return t("neverPlayed");
    };
    let day = at.with_timezone(&Local).date_naive();
    match (Local::now().date_naive() - day).num_days() {
        ..=0 => t("playedToday"),
        1 => t("playedYesterday"),
        days @ 2..=30 => t_count("playedDaysAgo", days as usize, &[]),
        _ => t_with("playedOn", &[("date", &day.format("%Y-%m-%d").to_string())]),
    }
}

/// What the instance does now, if anything: under its facts and over the
/// button.
pub fn activity(info: &InstanceInfo) -> Option<AnyElement> {
    match &info.state {
        InstanceState::Idle => None,
        InstanceState::Installing { progress } => {
            let percent = progress.map_or(0, |progress| progress.transfer.progress().percent());
            let id = SharedString::from(format!("install:{}", info.instance.id()));
            let bar = v_flex()
                .w_full()
                .gap_1p5()
                .child(muted(progress_line(*progress)))
                .child(widgets::progress_bar(id, i32::from(percent)));
            Some(bar.into_any_element())
        }
        InstanceState::Running { game } => {
            let line = h_flex()
                .gap_2()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(
                    div()
                        .flex_none()
                        .size_2()
                        .rounded_full()
                        .bg(theme::palette().positive),
                )
                .child(div().min_w_0().child(running_line(game)));
            Some(line.into_any_element())
        }
    }
}

fn card(info: &InstanceInfo, cx: &mut Context<InstancesPage>) -> AnyElement {
    let instance = &info.instance;
    let id = instance.id().to_string();
    let selector = format!("instance-{id}");
    let name = div()
        .flex_1()
        .min_w_0()
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
        .truncate()
        .child(instance.name.clone());
    let modpack = info
        .modpack
        .as_ref()
        .map(|pack| t_with("instanceModpack", &[("name", pack)]));
    let button = play::button(&id, Target::Instance(id.clone()), cx).w_full();
    let p = theme::palette();
    let card = v_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .min_w_0()
        .p_4()
        .gap_3()
        .rounded(theme::radius_card())
        .map(theme::card)
        .bg(p.surface)
        .role(Role::Button)
        .aria_label(instance.name.clone())
        .tab_index(0)
        .cursor_pointer()
        .focus_visible(|this| this.bg(p.control));
    widgets::glow(card, Colors::new(p.surface, p.control, p.text))
        .around_buttons()
        .on_click(cx.listener({
            let id = id.clone();
            move |page, event: &ClickEvent, window, cx| {
                if matches!(event, ClickEvent::Keyboard(_)) || !page.closes_a_menu {
                    page.open(id.clone(), window, cx);
                }
            }
        }))
        .child(
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .child(name)
                        .child(apart(menu::button(info, cx))),
                )
                .child(muted(facts(instance)))
                .children(modpack.map(|line| muted(line).truncate()))
                .child(muted(last_played(instance.last_played))),
        )
        .child(
            v_flex()
                .mt_auto()
                .gap_3()
                .children(activity(info))
                .child(apart(button)),
        )
        .into_any_element()
}

/// A press on `button` isn't one on the card around it.
fn apart(button: impl IntoElement) -> impl IntoElement {
    div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(button)
}

/// "12 h 5 min" of play, or nothing before the first minute.
pub fn time_played(seconds: u64) -> Option<SharedString> {
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    let (hours_text, minutes_text) = (hours.to_string(), minutes.to_string());
    let values = [
        ("hours", hours_text.as_str()),
        ("minutes", minutes_text.as_str()),
    ];
    match (hours, minutes) {
        (0, 0) => None,
        (0, _) => Some(t_with("timePlayedMinutes", &values)),
        _ => Some(t_with("timePlayed", &values)),
    }
}
