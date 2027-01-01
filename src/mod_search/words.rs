//! How a search is put into words.

use gpui::SharedString;
use quadrant_core::launcher::{
    broken_mod::{Crash, Round, RoundKind, Search, Suspect, Verdict, Waits},
    instance::ModSearch,
};
use quadrant_host::launcher::SearchInfo;

use crate::{
    i18n::{t, t_count, t_with},
    pages::in_words,
};

/// "Round 3 · about 2 left"
pub fn round(search: &Search) -> SharedString {
    let number = (search.told().len() + 1).to_string();
    let round = t_with("brokenModRound", &[("number", &number)]);
    // The one that is played counts too.
    match search.rounds_left().saturating_sub(1) {
        0 => round,
        left => format!("{round} · {}", t_count("brokenModLeft", left, &[])).into(),
    }
}

/// How far a search is, where there is only room for a line.
pub fn progress(info: &SearchInfo) -> SharedString {
    let search = info.search.rounds.search();
    match search.verdict() {
        Some(_) => t("brokenModIsOver"),
        None => t_with("brokenModGoesOn", &[("round", &round(search))]),
    }
}

/// What the user hears once the game of a round ended.
pub fn after_round(info: &SearchInfo, name: &str) -> SharedString {
    let rounds = &info.search.rounds;
    let key = match rounds.waits() {
        _ if rounds.search().verdict().is_some() => "brokenModOverIn",
        Waits::ForAnAnswer { .. } => "brokenModAsksIn",
        Waits::ForTheGame => "brokenModNextIn",
    };
    t_with(key, &[("name", name)])
}

/// What `round` is played with, and what for.
pub fn kind(round: &Round, search: &Search) -> SharedString {
    match round.kind {
        RoundKind::WithAll => t("brokenModWithAll"),
        RoundKind::WithNone => t("brokenModWithNone"),
        RoundKind::WithSome | RoundKind::Alone => {
            let all = search.suspects().len().to_string();
            t_count("brokenModWithSome", round.on.len(), &[("all", &all)])
        }
    }
}

/// Which mods no round has, if there are some.
pub fn left_out(search: &ModSearch) -> Option<SharedString> {
    let count = search.left_out.len();
    (count > 0).then(|| t_count("brokenModLeftOut", count, &[]))
}

/// Why the app didn't ask about the last round.
pub fn answered_itself(search: &Search) -> Option<SharedString> {
    search.answered_by_crash()?;
    Some(t(match search.told().len() {
        1 => "brokenModCrashedFirst",
        _ => "brokenModCrashedAgain",
    }))
}

/// What to say before the question, if the game crashed.
pub fn crash(crash: &Crash, search: &Search) -> SharedString {
    let first = search.told().first().and_then(|it| it.crash.as_ref());
    match (&crash.error, first.and_then(|it| it.error.as_ref())) {
        (Some(_), Some(_)) => t("brokenModOtherCrash"),
        (Some(_), None) => t("brokenModCrash"),
        (None, _) => t("brokenModCrashUnknown"),
    }
}

fn names<'a>(mods: impl IntoIterator<Item = &'a Suspect>) -> Option<String> {
    let names: Vec<_> = mods.into_iter().map(|it| it.name.as_str()).collect();
    in_words(&names)
}

fn names_at(search: &Search, places: &[usize]) -> Option<String> {
    let mods = places.iter();
    names(mods.filter_map(|place| search.suspects().get(*place)))
}

/// What came of it, and what there is to know about that.
pub fn verdict(verdict: &Verdict, search: &Search, world: bool) -> (SharedString, SharedString) {
    match verdict {
        Verdict::NotHere => {
            let hint = match world {
                true => "brokenModNotHereWorld",
                false => "brokenModNotHereHint",
            };
            (t("brokenModNotHere"), t(hint))
        }
        Verdict::NotTheMods => (t("brokenModNotTheMods"), t("brokenModNotTheModsHint")),
        Verdict::Found {
            mods,
            with,
            is_sure,
        } => {
            let heading = match (mods.len(), is_sure) {
                (1, true) => "brokenModFound",
                (1, false) => "brokenModFoundLikely",
                _ => "brokenModFoundSeveral",
            };
            let hint = match (names_at(search, with), mods.len()) {
                (Some(names), _) => t_with("brokenModFoundWith", &[("names", &names)]),
                (None, 1) => t("brokenModFoundHint"),
                (None, _) => t("brokenModFoundSeveralHint"),
            };
            (t(heading), hint)
        }
        Verdict::OneOf { with, .. } => {
            let hint = match names_at(search, with) {
                Some(names) => t_with("brokenModOneOfWith", &[("names", &names)]),
                None => t("brokenModOneOfHint"),
            };
            (t("brokenModOneOf"), hint)
        }
    }
}

/// What is turned off with the mod at `place`.
pub fn needing(search: &Search, place: usize) -> Option<SharedString> {
    let names = names(search.needing(place))?;
    Some(t_with("brokenModTurnsOffToo", &[("names", &names)]))
}
