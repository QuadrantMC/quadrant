//! The dialog of a search.

use gpui::{
    AnyElement, App, Context, Div, FontWeight, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    launcher::{
        broken_mod::{Answer, Round, RoundKind, Suspect, Verdict, Waits},
        repair::{Game, Repair},
    },
    models::ModSource,
    modpacks::items::PackItem,
};
use quadrant_host::launcher::{InstanceState, PlayOptions, SearchInfo, SuspectNow};

use super::{
    op::{Done, Op},
    words,
};
use crate::{
    dialog, fonts,
    game_crash::ModRepair,
    i18n::t,
    instances::{
        self, Instances,
        play::{self, Face},
    },
    ops::InFlight,
    theme::{self, Tone},
    web,
    widgets::{self, Button},
};

/// The one that is open.
struct Open(WeakEntity<SearchView>);

impl Global for Open {}

/// Whether the search of the instance `id` is on show.
pub fn is_open(id: &str, cx: &App) -> bool {
    let open = cx.try_global::<Open>().and_then(|open| open.0.upgrade());
    open.is_some_and(|view| {
        let view = view.read(cx);
        view.id == id && !view.is_closed
    })
}

/// A search, from the round that is next to what it found.
pub struct SearchView {
    /// The instance with the problem.
    id: String,
    /// As it was last drawn, which it stays while the dialog fades away.
    shown: Option<SearchInfo>,
    is_closed: bool,
}

impl SearchView {
    pub fn new(id: String, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<Op>::follow(cx);
        InFlight::<instances::Op>::follow(cx);
        let this = cx.weak_entity();
        cx.set_global(Open(this));
        Self {
            id,
            shown: None,
            is_closed: false,
        }
    }

    /// The dialog was closed. It is there for a moment after that.
    pub fn closed(&mut self) {
        self.is_closed = true;
    }

    /// A button that starts `op`, off while another one runs.
    fn button(
        &self,
        name: impl Into<SharedString>,
        tone: Tone,
        label: impl Into<SharedString>,
        op: Op,
        cx: &mut Context<Self>,
    ) -> Button {
        let selector = name.into();
        let runs = InFlight::<Op>::is_any(cx, |running| match (running, &op) {
            (Op::Answer { answer, .. }, Op::Answer { answer: of, .. }) => answer == of,
            (Op::TurnOff { place, .. }, Op::TurnOff { place: of, .. })
            | (Op::OtherVersion { place, .. }, Op::OtherVersion { place: of, .. }) => place == of,
            _ => std::mem::discriminant(running) == std::mem::discriminant(&op),
        });
        let waits = InFlight::<Op>::is_any(cx, |running| running.id() == self.id);
        widgets::small_pill_button(selector.clone(), tone, label, None, cx)
            .debug_selector(move || selector.to_string())
            .loading(runs && waits)
            .map(widgets::disabled_when(waits))
            .on_click(cx.listener(move |_, _, window, cx| start(op.clone(), window, cx)))
    }

    fn render_round(&self, info: &SearchInfo, round: &Round, cx: &mut Context<Self>) -> Div {
        let rounds = &info.search.rounds;
        let search = rounds.search();
        let left_out = (round.kind == RoundKind::WithAll)
            .then(|| words::left_out(&info.search))
            .flatten();
        let head = v_flex()
            .gap_1()
            .debug_selector(|| "search-round".into())
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(words::round(search)),
            )
            .child(words::kind(round, search))
            .children(left_out.map(widgets::hint));
        let round = v_flex().gap_4();
        if let Some(line) = play::state_line(&info.stand_in, &info.state, cx) {
            return round
                .child(head)
                .child(line)
                .child(widgets::hint(t("brokenModPlayHint")))
                .child(self.render_buttons(Some(self.render_play(info, cx)), info, cx));
        }
        match rounds.waits() {
            Waits::ForTheGame => round
                .children(words::answered_itself(search).map(widgets::hint))
                .child(head)
                .child(widgets::hint(t("brokenModPlayHint")))
                .child(self.render_buttons(Some(self.render_play(info, cx)), info, cx)),
            Waits::ForAnAnswer { crash } => {
                let crash = crash.as_ref().map(|crash| {
                    let error = crash.error.clone().map(|error| {
                        let line = div().text_xs().line_clamp(3);
                        fonts::in_log_font(line.text_color(theme::palette().text_muted), cx)
                            .child(SharedString::from(error))
                    });
                    v_flex()
                        .gap_1()
                        .debug_selector(|| "search-crash".into())
                        .child(words::crash(crash, search))
                        .children(error)
                });
                round
                    .child(head)
                    .children(crash)
                    .child(self.render_question(cx))
                    .child(self.render_buttons(Some(self.render_play(info, cx)), info, cx))
            }
        }
    }

    fn render_question(&self, cx: &mut Context<Self>) -> Div {
        let answers = [
            (
                "still-there",
                Tone::Control,
                "brokenModYes",
                Answer::StillThere,
            ),
            ("gone", Tone::Control, "brokenModNo", Answer::Gone),
            (
                "unclear",
                Tone::Control,
                "brokenModUnclear",
                Answer::Unclear,
            ),
        ];
        let answers = answers.map(|(name, tone, label, answer)| {
            let id = self.id.clone();
            self.button(name, tone, t(label), Op::Answer { id, answer }, cx)
        });
        v_flex()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(t("brokenModStillThere")),
            )
            .child(h_flex().flex_wrap().gap_2().children(answers))
    }

    /// Plays the round, again after it was played, or ends its game.
    fn render_play(&self, info: &SearchInfo, cx: &mut Context<Self>) -> Button {
        let id = info.stand_in.clone();
        let is_stopping = InFlight::<instances::Op>::is_any(
            cx,
            |op| matches!(op, instances::Op::Stop(stopped) if *stopped == id),
        );
        let face = match info.state {
            InstanceState::Idle => Face::Play,
            InstanceState::Installing { .. } => Face::Cancel,
            InstanceState::Running { .. } => Face::Stop,
        };
        if face != Face::Play {
            return play::face("round", face, is_stopping, cx).on_click(move |_, _, cx| {
                InFlight::start(instances::Op::Stop(id.clone()), cx);
            });
        }
        let starts = InFlight::<instances::Op>::is_any(
            cx,
            |op| matches!(op, instances::Op::Play { id: played, .. } if *played == id),
        );
        let waits = InFlight::<Op>::is_any(cx, |op| op.id() == self.id);
        let again = matches!(info.search.rounds.waits(), Waits::ForAnAnswer { .. });
        let button = match again {
            true => {
                let (tone, label) = (Tone::Control, t("brokenModPlayAgain"));
                widgets::small_pill_button("play-round-again", tone, label, None, cx)
                    .debug_selector(|| "play-round-again".into())
                    .loading(starts)
            }
            false => play::face("round", face, starts, cx),
        };
        button
            .map(widgets::disabled_when(starts || waits))
            .on_click(move |_, window, cx| {
                play::play_with(id.clone(), PlayOptions::default(), window, cx)
            })
    }

    /// What can be done at any time, after `play`.
    fn render_buttons(
        &self,
        play: Option<Button>,
        info: &SearchInfo,
        cx: &mut Context<Self>,
    ) -> Div {
        // A game that runs is the one of the round that the answer would be for.
        let is_idle = info.state == InstanceState::Idle;
        let has_answers = !info.search.rounds.search().told().is_empty();
        let undo = (is_idle && has_answers).then(|| {
            let undo = Op::Undo(self.id.clone());
            let (name, label) = ("undo-answer", t("brokenModUndo"));
            self.button(name, Tone::Control, label, undo, cx)
        });
        let end = Op::End(self.id.clone());
        let end = self.button("end-search", Tone::Control, t("brokenModEnd"), end, cx);
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(play)
                    .children(undo)
                    .child(end),
            )
            .child(widgets::hint(t("brokenModEndHint")))
    }

    fn render_verdict(
        &self,
        info: &SearchInfo,
        verdict: &Verdict,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let search = info.search.rounds.search();
        let mods = match verdict {
            Verdict::Found { mods, .. } | Verdict::OneOf { mods, .. } => mods.as_slice(),
            Verdict::NotHere | Verdict::NotTheMods => &[],
        };
        let left_out = matches!(verdict, Verdict::NotHere)
            .then(|| words::left_out(&info.search))
            .flatten();
        let (heading, hint) = words::verdict(verdict, search, info.search.world.is_some());
        let mods: Vec<_> = mods
            .iter()
            .filter_map(|place| Some((*place, search.suspects().get(*place)?)))
            .map(|(place, suspect)| self.render_found(info, place, suspect, cx))
            .collect();
        let list = (!mods.is_empty()).then(|| {
            v_flex()
                .id("found-mods")
                .gap_2()
                .max_h(dialog::room(window) * 0.5)
                .overflow_y_scroll()
                .children(mods)
        });
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .debug_selector(|| "search-verdict".into())
                    .gap_1()
                    .child(div().font_weight(FontWeight::BOLD).child(heading))
                    .child(widgets::hint(hint)),
            )
            .children(list)
            .children(left_out.map(widgets::hint))
            .child(self.render_buttons(None, info, cx))
    }

    /// A mod that it is or may be, with what helps.
    fn render_found(
        &self,
        info: &SearchInfo,
        place: usize,
        suspect: &Suspect,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let id = self.id.clone();
        let pack = info.search.modpack.clone();
        let turn_off = Op::TurnOff {
            id: id.clone(),
            place,
            pack: pack.clone(),
        };
        let name = format!("turn-off-{place}");
        let changed = info.changed.get(&place);
        let turn_off = (changed.is_none())
            .then(|| self.button(name, Tone::Control, t("turnOff"), turn_off, cx));
        let hint = match changed {
            Some(SuspectNow::Off) => Some(t("brokenModIsOff")),
            Some(SuspectNow::Gone) => Some(t("brokenModIsGone")),
            None => words::needing(info.search.rounds.search(), place),
        };
        let repair = pack
            .filter(|_| changed.is_none() && is_from_provider(&suspect.item))
            .and_then(|pack| repair_of(pack, suspect, &id, cx));
        let other = repair.map(|repair| {
            let repair = Box::new(repair);
            let other = Op::OtherVersion { id, place, repair };
            let (name, label) = (format!("other-version-{place}"), t("brokenModOtherVersion"));
            self.button(name, Tone::Control, label, other, cx)
        });
        let page = page_of(&suspect.item).map(|page| {
            let name = SharedString::from(format!("report-{place}"));
            let (selector, label) = (name.to_string(), t("brokenModReport"));
            widgets::small_pill_button(name, Tone::Control, label, None, cx)
                .debug_selector(move || selector)
                .on_click(move |_, _, cx| web::open_external(&page, cx))
        });
        let version = suspect.version.clone().map(|version| {
            div()
                .min_w_0()
                .truncate()
                .text_color(p.text_muted)
                .child(SharedString::from(version))
        });
        v_flex()
            .flex_none()
            .w_full()
            .gap_2()
            .p_3()
            .rounded(theme::radius_tile())
            .bg(p.page)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(SharedString::from(suspect.name.clone())),
                    )
                    .children(version),
            )
            .children(hint.map(widgets::hint))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(turn_off)
                    .children(other)
                    .children(page),
            )
            .into_any_element()
    }
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let instances = Instances::global(cx);
        if !self.is_closed {
            self.shown = instances.read(cx).search_of(&self.id).cloned();
        }
        let Some(info) = self.shown.clone() else {
            // It was ended elsewhere.
            return div().child(t("brokenModIsOver"));
        };
        let search = info.search.rounds.search();
        match (search.verdict(), search.round()) {
            (Some(verdict), _) => self.render_verdict(&info, verdict, window, cx),
            (None, Some(round)) => self.render_round(&info, &round, cx),
            (None, None) => div(),
        }
    }
}

/// Starts `op`, and closes the dialog if that was all there is to do.
fn start(op: Op, window: &mut Window, cx: &mut Context<SearchView>) {
    let (handle, this) = (window.window_handle(), cx.weak_entity());
    let then = move |result: &Result<Done, SharedString>, cx: &mut App| {
        let is_over = match result {
            Ok(Done::Ended) => true,
            Ok(Done::TurnedOff(_, goes_on) | Done::Changed(_, goes_on)) => goes_on.is_none(),
            Ok(Done::Searching(_)) | Err(_) => false,
        };
        let is_open = this.update(cx, |this, _| {
            !std::mem::replace(&mut this.is_closed, is_over)
        });
        if is_over && is_open.is_ok_and(|is_open| is_open) {
            let _ = handle.update(cx, |_, window, cx| window.close_dialog(cx));
        }
    };
    InFlight::start_then(op, then, cx);
}

fn is_from_provider(item: &PackItem) -> bool {
    matches!(
        item,
        PackItem::Mod {
            source: ModSource::CurseForge | ModSource::Modrinth,
            ..
        }
    )
}

fn repair_of(pack: String, suspect: &Suspect, id: &str, cx: &mut App) -> Option<ModRepair> {
    let instances = Instances::global(cx);
    let instance = &instances.read(cx).get(id)?.instance;
    Some(ModRepair {
        pack,
        name: suspect.name.clone(),
        game: Game {
            minecraft: instance.minecraft_version.clone(),
            loader: instance.loader.as_ref().map(|loader| loader.kind),
        },
        repair: Repair::Change {
            file: suspect.file.clone(),
        },
        link: None,
    })
}

/// Where its author is told of the problem.
fn page_of(item: &PackItem) -> Option<String> {
    let PackItem::Mod { source, id } = item else {
        return None;
    };
    // It is from a manifest, which can say anything.
    let is_plain = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_');
    if id.is_empty() || !id.chars().all(is_plain) {
        return None;
    }
    match source {
        ModSource::Modrinth => Some(format!("https://modrinth.com/mod/{id}")),
        ModSource::CurseForge => Some(format!("https://www.curseforge.com/projects/{id}")),
        ModSource::Online | ModSource::Quadrant => None,
    }
}
