//! The box that says why a game crashed, with the buttons that help.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    CrashId, Crashes,
    fix::Fix,
    offers::Outcome,
    op::Op,
    open_log,
    words::{self, Detail, NAMED},
};
use crate::{
    assets::MdIcon,
    fonts,
    i18n::{t, t_with},
    instances::{self, Instances, play},
    launcher, mod_search,
    ops::InFlight,
    sign_in::{self, SignIn},
    theme::{self, Tone},
    widgets::{self, Button},
};

type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a note stands on, which decides where else it leads.
#[derive(Clone)]
pub enum Place {
    /// The card of the instance in the list, which has its own Play button. It
    /// leads to the log.
    List,
    /// The log itself. It leads to the report of the crash, if there is one and
    /// that isn't on show already.
    Log { open_report: Option<Press> },
}

/// Says why the run `id` crashed. While that is looked for it is as high as
/// with a short answer.
pub struct CrashNote {
    id: CrashId,
    place: Place,
    crashes: Entity<Crashes>,
    instances: Entity<Instances>,
}

impl CrashNote {
    pub fn new(id: CrashId, place: Place, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let crashes = Crashes::global(cx);
            let instances = Instances::global(cx);
            cx.observe(&crashes, |_, _, cx| cx.notify()).detach();
            cx.observe(&instances, |_, _, cx| cx.notify()).detach();
            // To play may need a Quadrant ID.
            let sign_in = SignIn::global(cx);
            cx.observe(&sign_in, |_, _, cx| cx.notify()).detach();
            launcher::observe(cx, |_: &mut Self, cx| cx.notify());
            InFlight::<Op>::follow(cx);
            InFlight::<instances::Op>::follow(cx);
            crashes.update(cx, |crashes, cx| drop(crashes.look(&id, cx)));
            Self {
                id,
                place,
                crashes,
                instances,
            }
        })
    }

    fn render_words(&self, cx: &App) -> Div {
        let crashes = self.crashes.read(cx);
        let (headline, mut details) = match crashes.found(&self.id) {
            Some(found) => (
                words::headline(&found.explanation).unwrap_or_else(|| t("crashNoReason")),
                words::details(&found.explanation),
            ),
            None => (t("crashLooking"), Vec::new()),
        };
        if let Some(found) = crashes.found(&self.id) {
            let lacking = crashes
                .progress
                .lacking(&found.fixes)
                .into_iter()
                .take(NAMED);
            details.extend(lacking.map(|(repair, lack)| Detail::Ours(words::lack(repair, lack))));
        }
        let details = details.into_iter().map(|line| {
            // What a mod or the game says can be of any length.
            let shown = div().text_color(theme::palette().text_muted).line_clamp(2);
            match line {
                Detail::Ours(line) => shown.text_sm().child(line),
                Detail::Quoted(line) => fonts::in_log_font(shown.text_xs(), cx).child(line),
            }
        });
        v_flex()
            .debug_selector(|| "crash-words".into())
            .min_w_0()
            .min_h(rems(2.875))
            .gap_0p5()
            .child(div().font_weight(FontWeight::BOLD).child(headline))
            .children(details)
    }

    fn render_first(&self, cx: &App) -> Option<Button> {
        let (name, tone, label, press): (_, _, _, Press) = match &self.place {
            Place::List => {
                let id = self.id.instance.clone();
                let open: Press = Rc::new(move |window, cx| open_log(&id, window, cx));
                ("open-the-log", Tone::Control, t("openTheLog"), open)
            }
            Place::Log { open_report } => (
                "open-report",
                Tone::Control,
                t("openCrashReport"),
                open_report.clone()?,
            ),
        };
        let button = widgets::small_pill_button(name, tone, label, None, cx)
            .debug_selector(move || name.into())
            .on_click(move |_, window, cx| press(window, cx));
        Some(button)
    }

    /// Finds the mod that did it, where nothing says which one it was.
    fn render_search(&self, info: &InstanceInfo, cx: &App) -> Option<Button> {
        let found = self.crashes.read(cx).found(&self.id)?;
        if words::headline(&found.explanation).is_some() || !mod_search::is_for(info) {
            return None;
        }
        let id = info.instance.id().to_string();
        let has_one = self.instances.read(cx).search_of(&id).is_some();
        let label = match has_one {
            true => t("brokenModGoOn"),
            false => t("brokenModFind"),
        };
        let button = widgets::small_pill_button("find-broken-mod", Tone::Control, label, None, cx)
            .debug_selector(|| "find-broken-mod".into())
            .on_click(move |_, window, cx| mod_search::open(id.clone(), window, cx));
        Some(button)
    }

    fn render_fix(&self, nth: usize, fix: &Fix, info: &InstanceInfo, cx: &App) -> Button {
        let is_idle = info.state == InstanceState::Idle;
        let button = |label: SharedString, icon| {
            widgets::small_pill_button(("fix", nth), Tone::Control, label, icon, cx)
                .debug_selector(move || format!("fix-{nth}"))
        };
        if let Some(pack) = fix.pack() {
            let progress = &self.crashes.read(cx).progress;
            let turn_on = match fix {
                Fix::TurnOff { jar, name } => {
                    progress.turned_off.get(jar).map(|items| Op::TurnOn {
                        jar: jar.clone(),
                        name: name.clone(),
                        items: items.clone(),
                    })
                }
                _ => None,
            };
            let label = match &turn_on {
                Some(Op::TurnOn { name, .. }) => t_with("crashTurnOn", &[("name", name)]),
                _ => fix.label(),
            };
            let is_done = fix.repair().and_then(|it| progress.outcome(it)) == Some(Outcome::Done);
            let runs = InFlight::<Op>::is_any(cx, |op| op.is_of(fix));
            let waits = InFlight::<Op>::is_any(cx, |op| op.pack() == pack);
            let (fix, info) = (fix.clone(), info.clone());
            return button(label, is_done.then_some(MdIcon::Check))
                .loading(runs)
                .map(widgets::disabled_when(!is_idle || waits || is_done))
                .on_click(move |_, window, cx| match &turn_on {
                    Some(op) => {
                        InFlight::start(op.clone(), cx);
                    }
                    None => fix.press(&info, window, cx),
                });
        }
        let is_made = fix.is_made(info);
        let (fix, info) = (fix.clone(), info.clone());
        button(fix.label(), is_made.then_some(MdIcon::Check))
            .map(widgets::disabled_when(is_made))
            .on_click(move |_, window, cx| fix.press(&info, window, cx))
    }

    fn render_play(&self, info: &InstanceInfo, cx: &mut App) -> Button {
        if launcher::needs_sign_in(cx) {
            return sign_in::to_play("again", cx);
        }
        let id = self.id.instance.clone();
        let starts = InFlight::<instances::Op>::is_any(cx, |op| {
            matches!(op, instances::Op::Play { .. }) && op.instance() == Some(&id)
        });
        let is_idle = info.state == InstanceState::Idle;
        let (tone, label, icon) = (Tone::Control, t("playAgain"), MdIcon::PlayArrow);
        widgets::wide_button("play-again", tone, label, icon, cx)
            .debug_selector(|| "play-again".into())
            .loading(starts)
            .map(widgets::disabled_when(!is_idle || starts))
            .on_click(move |_, window, cx| play::play(id.clone(), false, window, cx))
    }
}

impl Render for CrashNote {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let info = self.instances.read(cx).get(&self.id.instance).cloned();
        let crashes = self.crashes.read(cx);
        let found = crashes.found(&self.id);
        let offers = found.map(|found| crashes.progress.offers(&found.fixes));
        let fixes: Vec<_> = match (&info, offers) {
            (Some(info), Some(offers)) => {
                let offers = offers.iter().enumerate();
                offers
                    .map(|(nth, fix)| self.render_fix(nth, fix, info, cx))
                    .collect()
            }
            _ => Vec::new(),
        };
        let search = info.as_ref().and_then(|info| self.render_search(info, cx));
        let play = match self.place {
            Place::List => None,
            Place::Log { .. } => info.as_ref().map(|info| self.render_play(info, cx)),
        };
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .min_h(rems(2.25))
            .children(self.render_first(cx))
            .children(fixes)
            .children(search)
            .children(play);
        let note = v_flex()
            .debug_selector(|| "crash-note".into())
            .w_full()
            .gap_3()
            .p_4()
            .child(self.render_words(cx))
            .child(buttons);
        match self.place {
            // The entry around it is a card already.
            Place::List => note
                .rounded(theme::radius_tile())
                .bg(theme::palette().surface),
            Place::Log { .. } => note
                .rounded(theme::radius_card())
                .map(theme::card)
                .bg(theme::palette().surface),
        }
    }
}
