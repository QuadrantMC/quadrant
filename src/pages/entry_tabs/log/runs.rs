//! The runs to choose from: what each is called and the list that offers them.

use std::sync::Arc;

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    SharedString, Styled as _, Subscription, Window, div, rems,
};
use gpui_component::{
    Icon, IndexPath, h_flex,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    v_flex,
};
use quadrant_core::launcher::logs::{Run, RunKind};

use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    theme,
};

/// How a run goes or went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fate {
    Running,
    Crashed,
    /// It ended, or nothing tells of a crash.
    Ended,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub run: Arc<Run>,
    pub fate: Fate,
}

impl Row {
    fn icon(&self) -> MdIcon {
        match self.fate {
            Fate::Running => MdIcon::PlayArrow,
            Fate::Crashed => MdIcon::Warning,
            Fate::Ended => MdIcon::Description,
        }
    }

    /// "Today, 12:01"
    pub fn date(&self) -> SharedString {
        when(self.run.begun.unwrap_or(self.run.ended))
    }

    /// "1 h 12 min", of a run that ended and says when it began.
    pub fn length(&self) -> Option<SharedString> {
        let begun = self.run.begun.filter(|_| self.fate != Fate::Running)?;
        let minutes = (self.run.ended - begun).num_minutes();
        Some(match minutes {
            ..1 => t("runUnderAMinute"),
            1..60 => t_with("runMinutes", &[("minutes", &minutes.to_string())]),
            _ => {
                let (hours, minutes) = ((minutes / 60).to_string(), (minutes % 60).to_string());
                t_with("runHours", &[("hours", &hours), ("minutes", &minutes)])
            }
        })
    }

    /// What is under the title.
    fn note(&self) -> String {
        let crashed =
            (self.fate == Fate::Crashed && !self.run.is_report()).then(|| t("runCrashed"));
        let date = (self.run.kind != RunKind::Log).then(|| self.date());
        let parts = match self.run.kind {
            RunKind::Last => [date, self.length()],
            RunKind::Log => [self.length(), crashed],
            RunKind::Debug => [date, crashed],
            RunKind::CrashReport | RunKind::JavaCrash => [date, None],
        };
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        match parts.is_empty() {
            true => self.run.name.clone(),
            false => parts.join(" · "),
        }
    }
}

impl SelectItem for Row {
    type Value = String;

    fn title(&self) -> SharedString {
        match (self.run.kind, self.fate) {
            (RunKind::Last, Fate::Running) => t("runRunning"),
            (RunKind::Last, Fate::Crashed) => t("runLastCrashed"),
            (RunKind::Last, Fate::Ended) => t("runLast"),
            (RunKind::Log, _) => self.date(),
            (RunKind::Debug, _) => t("runDebugLog"),
            (RunKind::CrashReport, _) => t("runCrashReport"),
            (RunKind::JavaCrash, _) => t("runJavaCrash"),
        }
    }

    /// Shorter, since the note under it says that the run crashed.
    fn display_title(&self) -> Option<AnyElement> {
        (self.run.kind == RunKind::Last && self.fate == Fate::Crashed)
            .then(|| t("runLast").into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let words = v_flex()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .child(self.title()),
            )
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(theme::palette().text_muted)
                    .child(self.note()),
            );
        h_flex()
            .py_1()
            .gap_3()
            .min_w_0()
            .child(Icon::new(self.icon()).size_5().flex_shrink_0())
            .child(words)
    }

    fn value(&self) -> &String {
        &self.run.name
    }
}

/// "Today, 12:01", "Yesterday, 21:14", "2026-12-28, 18:40", on this
/// computer's clock.
pub fn when(at: DateTime<Utc>) -> SharedString {
    let (at, today) = (at.with_timezone(&Local), Local::now().date_naive());
    let time = at.format("%H:%M").to_string();
    let day = at.date_naive();
    if day == today {
        t_with("timeToday", &[("time", &time)])
    } else if Some(day) == today.pred_opt() {
        t_with("timeYesterday", &[("time", &time)])
    } else {
        at.format("%Y-%m-%d, %H:%M").to_string().into()
    }
}

/// The select over the runs. An instance can have hundreds.
pub struct RunPicker {
    state: Entity<SelectState<SearchableVec<Row>>>,
    rows: Vec<Row>,
    _picked: Subscription,
}

impl RunPicker {
    pub fn new<V: 'static>(
        on_pick: impl Fn(&mut V, String, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let rows = SearchableVec::new(Vec::<Row>::new());
        let state = cx.new(|cx| SelectState::new(rows, None, window, cx));
        let _picked = cx.subscribe(&state, move |view, _, event, cx| {
            if let SelectEvent::Confirm(Some(name)) = event {
                on_pick(view, name.clone(), cx);
            }
        });
        Self {
            state,
            rows: Vec::new(),
            _picked,
        }
    }

    /// Lists `rows` with the one called `shown` picked.
    pub fn offer(
        &mut self,
        rows: Vec<Row>,
        shown: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let place = rows
            .iter()
            .position(|row| Some(row.run.name.as_str()) == shown);
        let is_new = rows != self.rows;
        self.state.update(cx, |state, cx| {
            if is_new {
                state.set_items(SearchableVec::new(rows.clone()), window, cx);
            }
            let place = place.map(|row| IndexPath::default().row(row));
            if is_new || state.selected_index(cx) != place {
                state.set_selected_index(place, window, cx);
            }
        });
        self.rows = rows;
    }

    pub fn element(&self) -> impl IntoElement + use<> {
        let select = Select::new(&self.state)
            .appearance(false)
            .accessibility_label(t("runs"))
            .placeholder(t("runNone"))
            .menu_width(rems(18.));
        div().w(rems(11.)).flex_shrink_0().child(
            theme::field(select)
                .font_weight(FontWeight::BOLD)
                .h_10()
                .rounded(theme::radius_pill()),
        )
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    fn row(kind: RunKind, fate: Fate, minutes: Option<i64>) -> Row {
        let ended = Local::now().to_utc();
        let run = Run {
            name: "2026-12-28-1.log.gz".to_string(),
            kind,
            begun: minutes.map(|minutes| ended - TimeDelta::minutes(minutes)),
            ended,
            size: 1,
            report: None,
            path: Default::default(),
        };
        Row {
            run: Arc::new(run),
            fate,
        }
    }

    #[test]
    fn every_run_says_which_one_it_is() {
        let ended = row(RunKind::Log, Fate::Ended, Some(72));
        assert_eq!(ended.note(), "1 h 12 min");
        let crashed = row(RunKind::Log, Fate::Crashed, Some(5));
        assert_eq!(crashed.note(), "5 min · Crashed");
        assert_eq!(
            row(RunKind::Log, Fate::Crashed, Some(0)).note(),
            "Under a minute · Crashed"
        );
        // What says nothing of itself has at least the name of its file.
        assert_eq!(
            row(RunKind::Log, Fate::Ended, None).note(),
            "2026-12-28-1.log.gz"
        );
        let running = row(RunKind::Last, Fate::Running, Some(3));
        assert_eq!(running.title(), "Running now");
        assert_eq!(running.length(), None);
        let report = row(RunKind::CrashReport, Fate::Crashed, None);
        assert_eq!(report.note(), report.date());
    }

    #[test]
    fn a_day_is_named_while_it_is_near() {
        let at = |days: i64| when((Local::now() - TimeDelta::days(days)).to_utc());
        assert!(at(0).starts_with("Today, "), "{}", at(0));
        assert!(at(1).starts_with("Yesterday, "), "{}", at(1));
        assert!(at(9).starts_with("20"), "{}", at(9));
    }
}
