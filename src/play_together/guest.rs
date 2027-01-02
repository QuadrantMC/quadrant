//! The dialog of whoever goes into a friend's world: who let them in, what is
//! installed for it, one button, and how far it is until the game starts.

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, dialog::DialogId, h_flex, v_flex};
use quadrant_core::{account::play::JoinBy, error::ErrorCode, links::PlayCode};
use quadrant_host::{
    launcher::PlayOptions,
    play_together::{
        WayTaken,
        joining::{JoinStep, Joining, PackHere, Plan, PlannedPack},
    },
};

use super::{
    Op, Together,
    host::waiting,
    way::{self, Plays},
};
use crate::{
    backend::Backend,
    dialog::{self, About, Ask, Ready},
    i18n::{describe, t, t_with},
    instances::{
        Instances,
        play::{self, Game},
    },
    ops::{self, InFlight, op_button},
    pages::{
        modpack_review::{self as review, Review},
        muted,
    },
    snackbar::{self, SnackbarKind},
    social::person,
    theme::Tone,
    widgets::{self, Button},
};

/// Asks to come into a world, in place of any other, and opens the dialog about
/// it. Whoever hasn't said how to connect to its host is asked first.
pub fn join(by: JoinBy, window: &mut Window, cx: &mut App) {
    join_then(by, |_, _| {}, window, cx);
}

/// [`join`], with `begun` called unless the user cancels before anything is sent.
pub fn join_then(
    by: JoinBy,
    begun: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let plays = Plays::InTheirWorld(by.clone());
    let begin = move |agrees, window: &mut Window, cx: &mut App| {
        let together = Together::global(cx);
        let open = together.update(cx, |together, _| together.guest_dialog.take());
        if let Some(open) = open {
            window.close_dialog_by_id(open, cx);
        }
        start(by, agrees, cx);
        show(window, cx);
        begun(window, cx);
    };
    way::settle(plays, begin, window, cx);
}

pub(super) fn start(by: JoinBy, agrees: bool, cx: &mut App) {
    Together::global(cx).update(cx, |together, _| {
        together.joined_by = Some(by.clone());
        together.agreed_to_join = agrees;
        together.question.may_follow_join = !agrees;
    });
    InFlight::start(Op::Join { by, agrees }, cx);
}

/// Tries to get into the same world once more, as the user agreed to for it.
/// Where the last try ended because they didn't, they are asked.
fn try_again(window: &mut Window, cx: &mut App) {
    let together = Together::global(cx).read(cx);
    let Some(by) = together.joined_by.clone() else {
        return;
    };
    let needs_direct = Some(ErrorCode::PlayDirectOnly) == together.step().and_then(why_out);
    if !needs_direct {
        return start(by, together.agreed_to_join, cx);
    }
    let plays = Plays::InTheirWorld(by.clone());
    let begin = move |agrees, _: &mut Window, cx: &mut App| start(by, agrees, cx);
    way::ask_directly(plays, begin, window, cx);
}

fn why_out(step: &JoinStep) -> Option<ErrorCode> {
    match step {
        JoinStep::Ended(why) => Some(*why),
        _ => None,
    }
}

/// Asks before a link is followed, which anybody can have made: the host learns
/// who the user is.
pub fn follow_link(code: Option<PlayCode>, window: &mut Window, cx: &mut App) {
    let Some(code) = code else {
        let unknown = describe(ErrorCode::PlayCodeUnknown.into());
        return snackbar::show(cx, SnackbarKind::Error, unknown);
    };
    let left = Together::global(cx).read(cx).joining().and_then(|joining| {
        let world = joining.world.as_ref()?;
        let is_over = matches!(joining.step, JoinStep::Ended(_));
        (!is_over).then(|| t_with("playLinkLeaves", &[("name", &world.world_name)]))
    });
    let body = move |_: &mut Window, _: &mut App| {
        let texts = [Some(t("playLinkText")), left.clone()];
        v_flex().gap_3().children(texts.into_iter().flatten())
    };
    Ask::new(t("playLinkTitle"), t("join"))
        .about(About::PlayingTogether)
        .open(
            body,
            move |window, cx| join(JoinBy::Code(code), window, cx),
            window,
            cx,
        );
}

/// What can be done now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Next {
    Wait,
    Play {
        installs: bool,
    },
    TryAgain,
    /// Nothing but to close the dialog.
    Close,
}

/// Opens the dialog about the world that the user is on the way to.
pub fn show(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| GuestDialog::new(window, cx));
    let (labelled, over, noted, ready, confirmed) = (
        view.clone(),
        view.clone(),
        view.clone(),
        view.clone(),
        view.clone(),
    );
    let opened = Ask::new(t("playTogether"), t("play"))
        .about(About::PlayingTogether)
        .confirm_with(move |cx| {
            t(match labelled.read(cx).next(cx) {
                Next::Play { installs: true } => "installAndPlay",
                Next::Play { installs: false } | Next::Wait => "play",
                Next::TryAgain => "tryAgain",
                Next::Close => "close",
            })
        })
        .over_when(move |cx| over.read(cx).next(cx) == Next::Close)
        .notes(move |cx| noted.read(cx).notes(cx))
        .stays()
        .on_cancel(|_, cx| {
            let plays_elsewhere = Together::global(cx).update(cx, |together, _| {
                together.guest_dialog = None;
                together.address().is_some()
            });
            if !plays_elsewhere {
                InFlight::start(Op::Leave, cx);
            }
        })
        .open_form(
            move |_, _| view.clone(),
            move |cx| match ready.read(cx).next(cx) {
                Next::Wait if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Play(_))) => {
                    Ready::Working
                }
                Next::Wait => Ready::No,
                _ => Ready::Yes,
            },
            move |id, window, cx| confirm(confirmed.read(cx).next(cx), id, window, cx),
            window,
            cx,
        );
    Together::global(cx).update(cx, |together, _| together.guest_dialog = opened);
}

fn confirm(next: Next, dialog: DialogId, window: &mut Window, cx: &mut App) {
    match next {
        Next::Wait => {}
        Next::Play { .. } => play(PlayOptions::default(), window, cx),
        Next::TryAgain => try_again(window, cx),
        Next::Close => {
            window.close_dialog_by_id(dialog, cx);
            let is_over = Together::global(cx).update(cx, |together, _| {
                together.guest_dialog = None;
                matches!(together.step(), Some(JoinStep::Ended(_)))
            });
            if is_over {
                InFlight::start(Op::Leave, cx);
            }
        }
    }
}

/// Installs what is needed and starts the game, which closes the dialog. What
/// only the user can say is asked over it.
fn play(how: PlayOptions, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let asked = how.clone();
    InFlight::start_then(
        Op::Play(how),
        move |result, cx| {
            let Ok(outcome) = result else { return };
            let together = Together::global(cx);
            let _ = handle.update(cx, |_, window, cx| {
                if let crate::instances::Outcome::Done = outcome {
                    let open = together.update(cx, |together, _| together.guest_dialog.take());
                    if let Some(open) = open {
                        window.close_dialog_by_id(open, cx);
                    }
                    return;
                }
                let plans = match together.read(cx).step() {
                    Some(JoinStep::Ready(plan)) => plan.instance.clone(),
                    _ => None,
                };
                let game = Game {
                    id: plans.unwrap_or_default(),
                    play: |_, how, window, cx| play(how, window, cx),
                    has_demo: false,
                };
                play::ask_about(outcome, game, asked, window, cx);
            });
        },
        cx,
    );
}

/// Whether another try can work where the last one ended with `why`.
pub(super) fn may_work_again(why: ErrorCode) -> bool {
    !matches!(
        why,
        ErrorCode::PlayOver
            | ErrorCode::PlayCodeUnknown
            | ErrorCode::PlayRefused
            | ErrorCode::PlayUnavailable
            | ErrorCode::SocialUnavailable
            | ErrorCode::PersonIsYou
            | ErrorCode::QuadrantTooOld
    )
}

/// The modpack that there is something to install of.
fn to_install(plan: &Plan) -> Option<&PlannedPack> {
    let pack = plan.modpack.as_ref();
    pack.filter(|pack| pack.here != PackHere::Same)
}

struct GuestDialog {
    together: Entity<Together>,
    /// What to know of the modpack before it is installed, by its contents.
    review: Option<(String, Review)>,
    /// The modpack that is being looked at.
    looked_at: Option<String>,
    looking: Task<()>,
    /// Where the dialog opens, so that no button gets an Enter before there is
    /// something to confirm.
    start: FocusHandle,
    scroll: ScrollHandle,
}

impl GuestDialog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let together = Together::global(cx);
        cx.observe_in(&together, window, |this, _, window, cx| {
            this.look(cx);
            this.ask_if_refused(window, cx);
            cx.notify();
        })
        .detach();
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<Op>::follow(cx);
        let mut this = Self {
            together,
            review: None,
            looked_at: None,
            looking: Task::ready(()),
            start: cx.focus_handle().tab_stop(true).tab_index(0),
            scroll: ScrollHandle::default(),
        };
        this.look(cx);
        this
    }

    fn joining<'a>(&self, cx: &'a App) -> Option<&'a Joining> {
        self.together.read(cx).joining()
    }

    fn plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        match &self.joining(cx)?.step {
            JoinStep::Ready(plan) => Some(plan),
            _ => None,
        }
    }

    /// The user wanted to come through the server, which says that they can't.
    /// Who was in the world already isn't asked without pressing anything.
    fn ask_if_refused(&self, window: &mut Window, cx: &mut Context<Self>) {
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Join { .. }));
        let is_refused = self.joining(cx).is_some_and(|joining| {
            joining.world.is_none() && why_out(&joining.step) == Some(ErrorCode::PlayDirectOnly)
        });
        if starts || !is_refused {
            return;
        }
        let may_ask = self.together.update(cx, |together, _| {
            std::mem::take(&mut together.question.may_follow_join)
        });
        if may_ask {
            window.defer(cx, try_again);
        }
    }

    /// Finds out what the modpack deserves a warning for.
    fn look(&mut self, cx: &mut Context<Self>) {
        let Some(pack) = self.plan(cx).and_then(to_install) else {
            return;
        };
        let (contents, mods) = (pack.contents.contents(), pack.contents.mods.clone());
        if self.looked_at.as_ref() == Some(&contents) {
            return;
        }
        self.looked_at = Some(contents.clone());
        if !review::has_uploaded_mods(&mods) {
            self.review = Some((contents, Review::of(&mods, &Default::default())));
            return;
        }
        let own = Backend::global(cx).run(cx, |host| async move {
            Ok(host.account().own_upload_hashes().await)
        });
        self.looking = cx.spawn(async move |this, cx| {
            let own = own.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.review = Some((contents, Review::of(&mods, &own)));
                cx.notify();
            });
        });
    }

    fn review(&self, pack: &PlannedPack) -> Option<&Review> {
        let (contents, review) = self.review.as_ref()?;
        (*contents == pack.contents.contents()).then_some(review)
    }

    fn next(&self, cx: &App) -> Next {
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Join { .. } | Op::Play(_)));
        let Some(joining) = self.joining(cx).filter(|_| !starts) else {
            return if starts { Next::Wait } else { Next::Close };
        };
        match &joining.step {
            JoinStep::Ended(why) if may_work_again(*why) => Next::TryAgain,
            JoinStep::Ended(_) => Next::Close,
            JoinStep::Ready(_) if joining.address.is_some() => Next::Close,
            JoinStep::Ready(plan) => self.next_with(plan),
            _ => Next::Wait,
        }
    }

    fn next_with(&self, plan: &Plan) -> Next {
        match to_install(plan) {
            None => Next::Play { installs: false },
            Some(pack) if self.review(pack).is_some() => Next::Play { installs: true },
            Some(_) => Next::Wait,
        }
    }

    /// What to know before the modpack is installed and the game starts.
    fn notes(&self, cx: &App) -> Vec<Div> {
        let Some(plan) = self.plan(cx) else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        if let Some(pack) = to_install(plan) {
            if pack.here == PackHere::Changed {
                let text = t_with("guestPackChanged", &[("name", &pack.contents.name)]);
                notes.push(
                    widgets::note_of_names(text).debug_selector(|| "changes-are-lost".into()),
                );
            }
            if let Some(review) = self.review(pack) {
                notes.extend(review::warnings("guest-review", review));
            }
        }
        if !plan.only_on_host.is_empty() {
            let names = plan.only_on_host.join(", ");
            let text = t_with("guestOnlyOnHost", &[("names", &names)]);
            notes.push(widgets::note_of_names(text).debug_selector(|| "only-on-host".into()));
        }
        notes
    }

    fn render_ready(&self, plan: &Plan, way: Option<WayTaken>, cx: &mut Context<Self>) -> Div {
        let text = match &plan.modpack {
            Some(pack) => {
                let key = match pack.here {
                    PackHere::Missing => "guestInstalls",
                    PackHere::Older | PackHere::Changed => "guestUpdates",
                    PackHere::Same => "guestHasAll",
                };
                t_with(key, &[("name", &pack.contents.name)])
            }
            None => t("guestNeedsNothing"),
        };
        let copy = copy_button(cx);
        let elsewhere = h_flex()
            .w_full()
            .flex_wrap()
            .gap_3()
            .justify_between()
            .child(muted(t("guestElsewhere")).flex_1().min_w_0())
            .child(copy);
        v_flex()
            .gap_4()
            .child(div().min_w_0().child(text))
            .children(way.map(way_line))
            .child(elsewhere)
    }

    fn render_address(
        &self,
        address: &str,
        plan: &Plan,
        way: Option<WayTaken>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (label, can_play) = match self.next_with(plan) {
            Next::Play { installs: true } => ("installAndPlay", true),
            next => ("play", next != Next::Wait),
        };
        let play_here = widgets::small_pill_button("play-here", Tone::Positive, t(label), None, cx)
            .debug_selector(|| "play-here".into())
            .map(widgets::disabled_when(!can_play))
            .on_click(|_, window, cx| play(PlayOptions::default(), window, cx));
        let leave =
            widgets::small_pill_button("leave-world", Tone::Control, t("leaveWorld"), None, cx)
                .debug_selector(|| "leave-world".into());
        let leave = op_button(leave, Op::Leave, ops::start, cx);
        v_flex()
            .gap_4()
            .child(
                div()
                    .min_w_0()
                    .child(t_with("guestAddress", &[("address", address)])),
            )
            .children(way.map(way_line))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children([copy_button(cx), play_here, leave]),
            )
    }

    fn render_step(&self, cx: &mut Context<Self>) -> Div {
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Join { .. }));
        let Some(joining) = self.joining(cx).filter(|_| !starts).cloned() else {
            return match starts {
                true => waiting(t("guestFinding")),
                false => div().child(t("guestLeft")),
            };
        };
        let host = joining.world.as_ref();
        let host = host.map_or_else(SharedString::default, |world| person::name(&world.host, cx));
        match &joining.step {
            JoinStep::Finding => waiting(t("guestFinding")),
            JoinStep::Asking => waiting(t_with("guestAsking", &[("name", &host)])),
            JoinStep::Connecting => waiting(t_with("guestConnecting", &[("name", &host)])),
            JoinStep::Ready(plan) => match &joining.address {
                Some(address) => self.render_address(address, plan, joining.way, cx),
                None => self.render_ready(plan, joining.way, cx),
            },
            JoinStep::Installing(_) => {
                let installed = self.together.read(cx).installed;
                let percent = installed.map_or(0, |progress| progress.percent());
                v_flex()
                    .gap_2()
                    .child(t("guestInstalling"))
                    .child(widgets::progress_bar("guest-progress", percent.into()))
            }
            JoinStep::Playing { instance } => {
                let instances = Instances::global(cx);
                let info = instances.read(cx).get(instance);
                let activity = match info.and_then(|info| play::activity_line(info, cx)) {
                    Some(line) => div().child(line),
                    None if joining.way.is_none() => {
                        waiting(t_with("guestConnecting", &[("name", &host)]))
                    }
                    None => waiting(t("guestStarting")),
                };
                v_flex()
                    .gap_4()
                    .child(activity)
                    .children(joining.way.map(way_line))
            }
            JoinStep::Ended(why) => div()
                .debug_selector(|| "guest-ended".into())
                .child(describe((*why).into())),
        }
    }
}

/// How the game gets to the host.
pub fn way_line(way: WayTaken) -> Div {
    let (part, text) = match way {
        WayTaken::Direct => ("plays-directly", "playsDirectly"),
        WayTaken::Relay => ("plays-through-server", "playsThroughServer"),
        WayTaken::Lost => ("direct-is-lost", "directLost"),
    };
    muted(t(text)).debug_selector(move || part.into())
}

fn copy_button(cx: &mut Context<GuestDialog>) -> Button {
    let copy =
        widgets::small_pill_button("copy-address", Tone::Control, t("copyAddress"), None, cx)
            .debug_selector(|| "copy-address".into());
    op_button(copy, Op::CopyAddress, ops::start, cx)
}

impl Render for GuestDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let world = self.joining(cx).and_then(|joining| joining.world.clone());
        let world = world.map(|world| {
            let facts =
                person::world_facts(&world.loader, &world.minecraft_version, world.mod_count);
            let lines = v_flex()
                .child(muted(world.world_name.clone()))
                .child(muted(facts));
            person::row(&world.host, Some(lines.into_any_element()), [], cx)
        });
        let parts = v_flex()
            .gap_4()
            .tab_group()
            .tab_index(1)
            .children(world)
            .child(self.render_step(cx));
        let room = match self.notes(cx).is_empty() {
            true => dialog::room(window),
            false => dialog::room_beside_notes(window),
        };
        div()
            .debug_selector(|| "guest-dialog".into())
            .track_focus(&self.start)
            .child(dialog::scrolling(
                "guest-dialog",
                &self.scroll,
                room,
                [parts],
            ))
    }
}
