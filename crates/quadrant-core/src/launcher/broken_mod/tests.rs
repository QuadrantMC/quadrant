//! Searches for made-up culprits. Who answers knows them and looks at nothing
//! but the mods that are on, as a player does.

use super::*;
use crate::modpacks::{items::PackItem, needs::LinkedMod};

/// Mods named by their places, where `needs` says which need which.
fn suspects(count: usize, needs: &[(usize, usize)]) -> Suspects {
    let suspect = |place: usize| -> Suspect {
        LinkedMod {
            item: PackItem::File(format!("{place}.jar")),
            name: place.to_string(),
            version: None,
            file: format!("{place}.jar"),
            needs: (needs.iter())
                .filter(|(mine, _)| *mine == place)
                .map(|(_, other)| *other)
                .collect(),
        }
        .into()
    };
    (0..count).map(suspect).collect::<Vec<_>>().into()
}

fn told(answer: Answer) -> Told {
    Told {
        answer,
        crash: None,
    }
}

/// Plays until it is over and returns how many rounds that took. The problem is
/// there when `is_there` says so of the mods that are on.
fn play(search: &mut Search, is_there: impl Fn(&BTreeSet<usize>) -> bool) -> usize {
    let mut rounds = 0;
    while let Some(round) = search.round() {
        rounds += 1;
        assert!(rounds < 100, "it never ends");
        for place in &round.on {
            let needs = whole(search, *place);
            assert!(needs.is_subset(&round.on), "{place} lacks what it needs");
        }
        if round.on.len() < 20 {
            // Each answer has to survive a restart of Quadrant.
            let kept = serde_json::to_string(search).unwrap();
            assert_eq!(serde_json::from_str::<Search>(&kept).unwrap(), *search);
        }
        search.tell(told(match is_there(&round.on) {
            true => Answer::StillThere,
            false => Answer::Gone,
        }));
    }
    rounds
}

fn whole(search: &Search, place: usize) -> BTreeSet<usize> {
    let units = &search.suspects;
    let unit = (0..units.units()).find(|unit| units.members(&[*unit]).contains(&place));
    units.with_needed(&[unit.unwrap()])
}

fn found(search: &Search) -> (Vec<usize>, Vec<usize>) {
    match search.verdict() {
        Some(Verdict::Found {
            mods,
            with,
            is_sure: true,
        }) => {
            let mut mods = mods.clone();
            mods.sort();
            (mods, with.clone())
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_single_mod_is_found_in_a_few_rounds_wherever_it_is() {
    for count in [1, 2, 3, 7, 64, 200] {
        for culprit in 0..count {
            let mut search = Search::new(suspects(count, &[]));
            let expected = search.rounds_left();
            let rounds = play(&mut search, |on| on.contains(&culprit));
            assert_eq!(found(&search), (vec![culprit], vec![]));
            assert!(rounds <= expected, "{rounds} of {expected} for {count}");
        }
    }
    let of_many = Search::new(suspects(200, &[])).rounds_left();
    assert_eq!(of_many, 11);
}

#[test]
fn two_that_only_fail_together_are_both_found() {
    for count in [2, 3, 12, 25] {
        for one in 0..count {
            for other in one + 1..count {
                let mut search = Search::new(suspects(count, &[]));
                play(&mut search, |on| on.contains(&one) && on.contains(&other));
                assert_eq!(found(&search).0, [one, other]);
            }
        }
    }
}

#[test]
fn three_that_only_fail_together_are_found_too() {
    let mut search = Search::new(suspects(30, &[]));
    let culprits = BTreeSet::from([3, 17, 28]);
    play(&mut search, |on| culprits.is_subset(on));
    assert_eq!(found(&search).0, [3, 17, 28]);
}

#[test]
fn a_library_is_found_and_not_what_needs_it() {
    // The library 9 is needed by most, and by 0 over 5.
    let needs = [(0, 5), (5, 9), (1, 9), (2, 9), (3, 9), (4, 8)];
    for culprit in 0..10 {
        let mut search = Search::new(suspects(10, &needs));
        play(&mut search, |on| on.contains(&culprit));
        let (mods, with) = found(&search);
        assert_eq!(mods, [culprit]);
        let needed: &[usize] = match culprit {
            0 => &[5, 9],
            1..=3 | 5 => &[9],
            4 => &[8],
            _ => &[],
        };
        assert_eq!(with, needed);
    }
}

#[test]
fn a_pair_is_found_among_mods_that_need_others() {
    let needs = [(0, 5), (5, 9), (1, 9), (2, 9), (3, 9), (4, 8)];
    for (one, other) in [(0, 4), (1, 2), (3, 8), (6, 9), (4, 5)] {
        let mut search = Search::new(suspects(10, &needs));
        play(&mut search, |on| on.contains(&one) && on.contains(&other));
        assert_eq!(found(&search).0, [one, other]);
    }
    // What needs the other culprit always has it, so that one names both.
    let mut search = Search::new(suspects(10, &needs));
    play(&mut search, |on| on.contains(&0) && on.contains(&9));
    assert_eq!(found(&search), (vec![0], vec![5, 9]));
}

#[test]
fn mods_that_need_each_other_are_named_together() {
    let needs = [(1, 2), (2, 1), (3, 1)];
    let mut search = Search::new(suspects(6, &needs));
    play(&mut search, |on| on.contains(&2));
    assert_eq!(found(&search), (vec![1, 2], vec![]));
}

#[test]
fn a_problem_of_no_mod_ends_it_at_once() {
    let mut search = Search::new(suspects(50, &[]));
    assert_eq!(play(&mut search, |_| true), 2);
    assert_eq!(search.verdict(), Some(&Verdict::NotTheMods));

    let mut search = Search::new(suspects(50, &[]));
    assert_eq!(play(&mut search, |_| false), 1);
    assert_eq!(search.verdict(), Some(&Verdict::NotHere));

    let mut nothing = Search::new(suspects(0, &[]));
    play(&mut nothing, |_| true);
    assert_eq!(nothing.verdict(), Some(&Verdict::NotTheMods));
}

#[test]
fn a_round_nobody_can_tell_of_is_gone_around() {
    for blind in 1..16 {
        let mut search = Search::new(suspects(16, &[]));
        let culprit = 10;
        while let Some(round) = search.round() {
            let is_blind = round.kind == RoundKind::WithSome && round.on.len() == blind;
            search.tell(told(match round.on.contains(&culprit) {
                _ if is_blind => Answer::Unclear,
                true => Answer::StillThere,
                false => Answer::Gone,
            }));
        }
        match search.verdict().unwrap() {
            Verdict::Found { mods, .. } => assert_eq!(mods, &[culprit]),
            // Only the round beside it could have told these apart.
            Verdict::OneOf { mods, with } => {
                assert!(mods.contains(&culprit) && mods.len() == 2, "{mods:?}");
                assert!(with.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn who_can_never_tell_gets_all_that_is_left() {
    let mut search = Search::new(suspects(4, &[]));
    search.tell(told(Answer::Unclear));
    assert_eq!(search.round().unwrap().kind, RoundKind::WithAll);
    search.tell(told(Answer::StillThere));
    while search.round().is_some() {
        search.tell(told(Answer::Unclear));
    }
    let all = Verdict::OneOf {
        mods: vec![0, 1, 2, 3],
        with: vec![],
    };
    assert_eq!(search.verdict(), Some(&all));
}

#[test]
fn what_was_not_played_alone_is_not_sure() {
    let mut search = Search::new(suspects(2, &[]));
    for answer in [Answer::StillThere, Answer::Gone, Answer::Gone] {
        search.tell(told(answer));
    }
    assert_eq!(search.round().unwrap().kind, RoundKind::Alone);
    search.tell(told(Answer::Unclear));
    let Some(Verdict::Found { mods, is_sure, .. }) = search.verdict() else {
        panic!("{search:?}");
    };
    assert_eq!((mods.as_slice(), is_sure), (&[1][..], &false));
}

#[test]
fn an_answer_can_be_taken_back_also_the_last_one() {
    let mut search = Search::new(suspects(8, &[]));
    play(&mut search, |on| on.contains(&5));
    let rounds = search.told().len();
    for left in (0..rounds).rev() {
        assert!(search.undo().is_some());
        assert_eq!(search.told().len(), left);
        assert!(search.round().is_some());
    }
    assert_eq!(search, Search::new(suspects(8, &[])));
    assert_eq!(search.undo(), None);
}

#[test]
fn only_the_same_crash_answers_by_itself() {
    let crash = |error: &str| Crash {
        error: Some(error.to_string()),
    };
    let yes = |search: &mut Search, crash| {
        search.tell(Told {
            answer: Answer::StillThere,
            crash,
        })
    };
    let mut search = Search::new(suspects(8, &[]));
    let first = crash("java.lang.NullPointerException: at 12");
    assert_eq!(search.answer_of(&first), Some(Answer::StillThere));
    yes(&mut search, Some(first));
    let again = crash("java.lang.NullPointerException: at 48");
    assert_eq!(search.answer_of(&again), Some(Answer::StillThere));
    let another = crash("java.lang.NoClassDefFoundError: a/B");
    assert_eq!(search.answer_of(&another), None);
    let of_another = crash("java.lang.NullPointerException: in another mod");
    assert_eq!(search.answer_of(&of_another), None);
    assert_eq!(search.answer_of(&Crash::default()), None);

    // Two that don't say why can be different ones, and the first can be another
    // than the problem that the user looks for.
    let mut search = Search::new(suspects(8, &[]));
    assert_eq!(search.answer_of(&Crash::default()), None);
    yes(&mut search, Some(Crash::default()));
    assert_eq!(search.answer_of(&Crash::default()), None);
    assert_eq!(search.answer_of(&again), None);
    assert_eq!(search.answered_by_crash(), None);

    // A problem that the user saw is another than any crash.
    let mut search = Search::new(suspects(8, &[]));
    yes(&mut search, None);
    assert_eq!(search.answer_of(&again), None);
}

#[test]
fn a_crash_answers_its_round_and_can_be_answered_otherwise() {
    let crash = |error: &str| {
        Some(Crash {
            error: Some(error.to_string()),
        })
    };
    let mut rounds = Rounds::new(suspects(8, &[]));
    assert!(rounds.answer(Answer::Gone).is_err(), "nothing was played");
    assert!(rounds.undo().is_err());
    rounds.ended(crash("a.Problem: 1"));
    assert_eq!(rounds.waits(), &Waits::ForTheGame);
    assert_eq!(rounds.search().round().unwrap().kind, RoundKind::WithNone);
    // Another crash than the one that is looked for, which the user is asked of.
    rounds.ended(crash("another.Problem"));
    let asks = Waits::ForAnAnswer {
        crash: crash("another.Problem"),
    };
    assert_eq!(rounds.waits(), &asks);
    let kept = serde_json::to_string(&rounds).unwrap();
    assert_eq!(serde_json::from_str::<Rounds>(&kept).unwrap(), rounds);
    rounds.answer(Answer::Gone).unwrap();
    rounds.ended(crash("a.Problem: 2"));
    assert_eq!(rounds.search().told().len(), 3);
    rounds.undo().unwrap();
    assert_eq!(
        rounds.waits(),
        &Waits::ForAnAnswer {
            crash: crash("a.Problem: 2")
        }
    );
    rounds.answer(Answer::Gone).unwrap();
    assert_eq!(rounds.search().told()[2].answer, Answer::Gone);
}
