//! The note of a deleted mod goes after 30 days, and no other.

use super::{memory::digest_of, *};

/// `days` go by, on each of which everybody's notes are tidied and `syncing`
/// sync.
pub async fn pass(cloud: &Cloud, days: usize, all: &[&Computer], syncing: &[&Computer]) {
    for _ in 0..days {
        cloud.with(|kept| kept.now += TimeDelta::days(1));
        let now = cloud.with(|kept| kept.now);
        all.iter().for_each(|it| it.tidy(now));
        for it in syncing {
            it.sync().await;
        }
    }
}

fn have_mods(all: &[&Computer], ids: &[&str]) {
    all.iter().for_each(|it| it.have_mods(ids));
}

/// Everything that this computer keeps of favorites and notes.
pub fn files(computer: &Computer) -> String {
    let files = [
        computer.pack().join(NOTES),
        computer.dir.path().join("library.json"),
    ];
    let read = |path: &_| std::fs::read_to_string(path).unwrap_or_default();
    files.iter().map(read).collect()
}

async fn two_with(text: &str) -> (Cloud, Computer, Computer) {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    one.write(None, "Pack", &[]);
    one.write(Some("a"), text, &["t"]);
    one.write(Some("b"), "Stays", &[]);
    one.sync().await;
    two.sync().await;
    (cloud, one, two)
}

fn posts(cloud: &Cloud) -> usize {
    cloud.with(|kept| kept.posts)
}

#[tokio::test]
async fn a_note_goes_everywhere_30_days_after_its_mod() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    let before = posts(&cloud);
    have_mods(&both, &["b"]);
    pass(&cloud, 30, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_some());
    assert!(both.iter().all(|it| files(it).contains("Secret")));
    assert_eq!(posts(&cloud), before + 1, "only one asks");

    pass(&cloud, 2, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(both.iter().all(|it| !files(it).contains("Secret")));
    assert!(both.iter().all(|it| !files(it).contains("modrinth:a")));
    assert_eq!(posts(&cloud), before + 2, "and one deletes");
    have_mods(&both, &["a", "b"]);
    pass(&cloud, 2, &both, &both).await;
    for it in both {
        let texts = [None, Some("a"), Some("b")].map(|slot| it.text(slot));
        assert_eq!(texts, ["Pack", "", "Stays"]);
    }
    assert_eq!(posts(&cloud), before + 2);
}

#[tokio::test]
async fn a_computer_that_has_the_mod_keeps_its_note() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    pass(&cloud, 2, &both, &both).await;
    let before = posts(&cloud);
    pass(&cloud, 70, &both, &both).await;
    assert_eq!(posts(&cloud), before, "one question and one answer");
    assert_eq!(two.text(Some("a")), "Secret");
    assert!(!files(&one).contains("Secret"));

    // What it has still comes with the mod, and the question comes up again.
    one.have_mods(&["a", "b"]);
    pass(&cloud, 1, &both, &both).await;
    assert_eq!(one.text(Some("a")), "Secret");
    one.have_mods(&["b"]);
    pass(&cloud, 70, &both, &both).await;
    assert_eq!(two.text(Some("a")), "Secret");
    assert_eq!(posts(&cloud), before + 2);

    // Also when it was off and nobody else synced since the question.
    one.have_mods(&["a", "b"]);
    pass(&cloud, 1, &both, &both).await;
    one.have_mods(&["b"]);
    pass(&cloud, 1, &both, &[&one]).await;
    pass(&cloud, 40, &both, &[]).await;
    two.sync().await;
    one.sync().await;
    assert_eq!(two.text(Some("a")), "Secret");
    assert!(cloud.note(&mod_key("a")).is_some());

    // Until the last one deletes the mod too.
    two.have_mods(&["b"]);
    pass(&cloud, 25, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_some());
    pass(&cloud, 7, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(!files(&two).contains("Secret"));
}

#[tokio::test]
async fn the_time_begins_anew_when_the_mod_was_back() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    pass(&cloud, 20, &both, &both).await;
    have_mods(&both, &["a", "b"]);
    assert_eq!(one.text(Some("a")), "Secret");
    pass(&cloud, 5, &both, &both).await;
    have_mods(&both, &["b"]);
    pass(&cloud, 29, &both, &both).await;
    have_mods(&both, &["a", "b"]);
    pass(&cloud, 40, &both, &both).await;
    for it in both {
        assert_eq!(it.text(Some("a")), "Secret");
        assert!(!files(it).contains("\"gone\""));
    }
    assert!(cloud.note(&mod_key("a")).is_some());
}

#[tokio::test]
async fn an_edit_within_the_time_wins() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    pass(&cloud, 29, &both, &[&one]).await;
    two.write(Some("a"), "Edited", &[]);
    pass(&cloud, 40, &both, &both).await;
    assert_eq!(two.text(Some("a")), "Edited");
    assert_eq!(cloud.note(&mod_key("a")).unwrap()["text"], "Edited");

    // Also one by a Quadrant that only sends back what it doesn't know.
    two.have_mods(&["b"]);
    pass(&cloud, 29, &both, &both).await;
    cloud.with(|kept| {
        let key = ("mod".to_string(), mod_key("a"));
        let mut value = kept.items[&key].0.clone();
        assert_eq!(value["mod"]["is"], "gone");
        value["note"]["text"] = "By an older one".into();
        kept.put("mod", &key.1, Some(value));
    });
    pass(&cloud, 29, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_some());
    pass(&cloud, 3, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_none());
}

#[tokio::test]
async fn it_goes_without_syncing_and_from_the_account_later() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    one.write(Some("b"), "", &[]);
    two.write(None, "Pack, by two", &[]);
    two.sync().await;
    pass(&cloud, 31, &both, &[]).await;
    assert!(!files(&one).contains("Secret"));
    // Nobody deleted that one, and what else happened is still known.
    let key = mod_key("a");
    for it in [&one, &two, &one, &two] {
        it.sync().await;
        assert!(cloud.note(&key).is_some());
    }
    assert_eq!(two.text(Some("a")), "Secret");
    assert_eq!(one.text(None), "Pack, by two");
    assert!(cloud.note(&mod_key("b")).is_none());

    // It asked when it could, and nobody answers any more.
    two.have_mods(&["b"]);
    pass(&cloud, 1, &both, &both).await;
    pass(&cloud, 31, &both, &[&one]).await;
    assert!(cloud.note(&key).is_none());
    assert!(!files(&one).contains("modrinth:a"));

    // A modpack that isn't synced, while nobody is signed in.
    let alone = Computer::new();
    std::fs::remove_file(alone.pack().join("quadrantSync.json")).unwrap();
    alone.write(Some("a"), "Secret", &[]);
    alone.have_mods(&["b"]);
    pass(&cloud, 30, &[&alone], &[]).await;
    assert!(files(&alone).contains("Secret"));
    pass(&cloud, 1, &[&alone], &[]).await;
    assert!(!alone.pack().join(NOTES).exists());
}

#[tokio::test]
async fn a_mod_that_is_back_after_its_note_went_gets_what_the_account_has() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    pass(&cloud, 31, &both, &[&two]).await;
    one.have_mods(&["a", "b"]);
    assert_eq!(one.text(Some("a")), "");
    one.sync().await;
    assert_eq!(one.text(Some("a")), "Secret");

    one.have_mods(&["b"]);
    pass(&cloud, 31, &both, &[&two]).await;
    one.have_mods(&["a", "b"]);
    // Saying nothing isn't deleting, and a new one joins the other.
    one.write(Some("a"), "", &[]);
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "Secret");
    one.have_mods(&["b"]);
    pass(&cloud, 31, &both, &[&two]).await;
    one.have_mods(&["a", "b"]);
    one.write(Some("a"), "New", &[]);
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "Secret\n\nNew");
    one.write(Some("a"), "", &[]);
    one.sync().await;
    two.sync().await;
    assert_eq!(two.text(Some("a")), "");
}

#[tokio::test]
async fn a_note_that_went_with_another_change_isnt_taken_for_deleted() {
    let (cloud, one, two) = two_with("Secret").await;
    one.have_mods(&["b"]);
    let pack = one.open();
    // Nothing of what is remembered of the account is looked at then.
    for day in 0..=30 {
        let now = cloud.with(|kept| kept.now) + TimeDelta::days(day);
        let lock = pack.lock().unwrap();
        pack.tidy_notes(&lock, now).unwrap();
    }
    assert!(pack.notes().mods.iter().all(|it| it.id != "a"));
    one.have_mods(&["a", "b"]);
    one.write(Some("a"), "", &[]);
    for it in [&one, &two] {
        it.sync().await;
        assert_eq!(it.text(Some("a")), "Secret");
    }
}

#[tokio::test]
async fn nobody_brings_back_what_went() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    one.sync().await;
    two.sync().await;
    // It was off for long, and then forgot what the account had.
    pass(&cloud, 31, &[&one], &[&one]).await;
    assert!(cloud.note(&mod_key("a")).is_none());
    let notes = std::fs::read(two.pack().join(NOTES)).unwrap();
    for forgets in [false, true] {
        std::fs::write(two.pack().join(NOTES), &notes).unwrap();
        if forgets {
            two.library.forget().unwrap();
        }
        for it in [&two, &one, &two] {
            it.sync().await;
            assert!(cloud.note(&mod_key("a")).is_none());
        }
    }
    pass(&cloud, 32, &both, &both).await;
    assert!(both.iter().all(|it| !files(it).contains("Secret")));
}

#[tokio::test]
async fn a_computer_that_forgot_what_the_account_had_deletes_an_old_note_too() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    both.iter()
        .for_each(|it| it.tidy(cloud.with(|kept| kept.now)));
    one.sync().await;
    pass(&cloud, 30, &[&two], &[]).await;
    two.library.forget().unwrap();
    two.sync().await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(!files(&two).contains("Secret"));
}

#[tokio::test]
async fn a_wrong_clock_deletes_nothing() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    let has = |it: &Computer| files(it).contains("Secret");
    let years = TimeDelta::days(3650);
    have_mods(&both, &["b"]);
    // Nobody syncs, so only this clock counts.
    let pass_days = async |days| pass(&cloud, days, &both, &[]).await;
    let now = || cloud.with(|kept| kept.now);
    pass_days(1).await;
    one.tidy(now() + years);
    one.tidy(now() + years + TimeDelta::hours(5));
    two.tidy(now() - years);
    pass_days(9).await;
    one.tidy(now() + years);
    one.tidy(now());
    pass_days(5).await;
    assert!(has(&one) && has(&two));
    pass_days(7).await;
    assert!(has(&two), "one look far back leaves most of the time");
    pass_days(9).await;
    assert!(!has(&one) && !has(&two));
}

#[tokio::test]
async fn in_the_account_only_its_own_clock_counts() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    pass(&cloud, 3, &both, &both).await;
    // A date from the future isn't one.
    let key = ("mod".to_string(), mod_key("a"));
    cloud.with(|kept| {
        let mut value = kept.items[&key].0.clone();
        value["mod"]["since"] = json!(kept.now + TimeDelta::days(3650));
        kept.put("mod", &key.1, Some(value));
    });
    // Nor does a mark on something else say anything.
    let pack = json!({ "note": { "text": "Pack" }, "mod": cloud.with(|kept| {
        let digest = digest_of(&json!({ "note": { "text": "Pack", "tags": [] } }));
        json!({ "is": "gone", "since": kept.now - TimeDelta::days(90), "note": digest })
    }) });
    cloud.with(|kept| kept.put("modpack", PACK, Some(pack)));
    pass(&cloud, 26, &both, &both).await;
    assert!(cloud.note(&key.1).is_some());
    assert_eq!(
        (one.text(None), two.text(None)),
        ("Pack".into(), "Pack".into())
    );
    pass(&cloud, 6, &both, &both).await;
    assert!(cloud.note(&key.1).is_none());
}

#[tokio::test]
async fn who_loses_the_mod_later_asks_anew() {
    let key = mod_key("a");
    // Back and gone again between two syncs, after its own question.
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    pass(&cloud, 29, &both, &both).await;
    one.have_mods(&["a", "b"]);
    one.tidy(cloud.with(|kept| kept.now));
    one.have_mods(&["b"]);
    pass(&cloud, 29, &both, &both).await;
    assert!(files(&one).contains("Secret") && cloud.note(&key).is_some());
    pass(&cloud, 4, &both, &both).await;
    assert!(!files(&one).contains("Secret") && cloud.note(&key).is_none());
    drop((cloud, one, two));

    // Or used for long in between, and nobody else syncs.
    let (cloud, one, two) = two_with("Secret").await;
    one.have_mods(&["b"]);
    pass(&cloud, 1, &[&one], &[&one]).await;
    one.have_mods(&["a", "b"]);
    pass(&cloud, 35, &[&one], &[]).await;
    one.have_mods(&["b"]);
    pass(&cloud, 29, &[&one], &[&one]).await;
    assert!(files(&one).contains("Secret") && cloud.note(&key).is_some());
    drop((cloud, one, two));

    // Or there until later than where the question came from.
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    pass(&cloud, 1, &both, &[&one]).await;
    pass(&cloud, 19, &both, &[]).await;
    two.have_mods(&["b"]);
    pass(&cloud, 1, &both, &[&two]).await;
    pass(&cloud, 28, &both, &both).await;
    assert!(files(&two).contains("Secret") && cloud.note(&key).is_some());
    let posts_then = posts(&cloud);
    pass(&cloud, 4, &both, &both).await;
    assert!(!files(&two).contains("Secret") && cloud.note(&key).is_none());
    assert_eq!(posts(&cloud), posts_then + 1);
}

#[tokio::test]
async fn what_an_older_quadrant_did_meanwhile_counts() {
    let (cloud, one, _two) = two_with("Secret").await;
    let file = one.pack().join(NOTES);
    let manifest = one.pack().join("modConfigV2.json");
    let edit = |path: &std::path::Path, edit: &dyn Fn(&mut serde_json::Value)| {
        let mut value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        edit(&mut value);
        std::fs::write(path, value.to_string()).unwrap();
    };
    one.have_mods(&["b"]);
    pass(&cloud, 29, &[&one], &[]).await;
    // The mod was back, its note was edited, and it was deleted again.
    edit(&file, &|notes| {
        let mods = notes["mods"].as_array_mut().unwrap();
        let of_a = mods.iter_mut().find(|it| it["id"] == "a").unwrap();
        of_a["text"] = "Edited".into();
    });
    pass(&cloud, 29, &[&one], &[]).await;
    assert!(files(&one).contains("Edited"));
    // Or only back.
    edit(&manifest, &|it| {
        it["quadrantVersion"] = "27.1.1-preview.13".into()
    });
    pass(&cloud, 29, &[&one], &[]).await;
    assert!(files(&one).contains("Edited"));
    // A change by this one doesn't hide that.
    edit(&manifest, &|it| it["quadrantVersion"] = "another".into());
    one.open().note(|_| Ok(())).unwrap();
    pass(&cloud, 29, &[&one], &[]).await;
    assert!(files(&one).contains("Edited"));
    pass(&cloud, 2, &[&one], &[]).await;
    assert!(!files(&one).contains("Edited"));
}

#[cfg(unix)]
#[tokio::test]
async fn nobody_asks_who_cant_remember_that() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    let may_write = |mode| {
        std::fs::set_permissions(one.pack(), Permissions::from_mode(mode)).unwrap();
    };
    one.have_mods(&["b"]);
    may_write(0o555);
    let before = posts(&cloud);
    for _ in 0..4 {
        two.sync().await;
        one.sync().await;
    }
    assert_eq!(posts(&cloud), before);
    may_write(0o755);
    for _ in 0..4 {
        one.sync().await;
        two.sync().await;
    }
    assert_eq!(posts(&cloud), before + 2, "one question and one answer");
    two.have_mods(&["b"]);
    pass(&cloud, 32, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_none());
}

#[tokio::test]
async fn a_mod_that_was_never_here_asks_nothing() {
    let (cloud, one, two) = two_with("Secret").await;
    let fresh = Computer::new();
    fresh.have_mods(&["b"]);
    let before = posts(&cloud);
    // The others are on holiday.
    pass(&cloud, 40, &[&fresh], &[&fresh]).await;
    assert_eq!(posts(&cloud), before);
    let all = [&one, &two, &fresh];
    pass(&cloud, 1, &all, &all).await;
    assert_eq!(two.text(Some("a")), "Secret");
}

#[tokio::test]
async fn notes_that_were_kept_without_a_date_begin_when_they_are_seen() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    assert!(!files(&one).contains("\"gone\""));
    one.sync().await;
    assert!(files(&one).contains("Secret"));
    pass(&cloud, 29, &both, &both).await;
    assert!(both.iter().all(|it| files(it).contains("Secret")));
    assert!(cloud.note(&mod_key("a")).is_some());
    pass(&cloud, 3, &both, &both).await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(both.iter().all(|it| !files(it).contains("Secret")));
}

#[tokio::test]
async fn a_question_that_isnt_taken_is_asked_later() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    // Somebody answered an earlier one.
    one.have_mods(&["b"]);
    pass(&cloud, 2, &both, &both).await;
    have_mods(&both, &["a", "b"]);
    pass(&cloud, 1, &both, &both).await;
    have_mods(&both, &["b"]);
    cloud.with(|kept| kept.fail_with = Some(500));
    assert!(one.try_sync().await.unwrap().failed.is_some());
    cloud.with(|kept| {
        kept.fail_with = None;
        kept.cut_answers = 1;
    });
    assert!(one.try_sync().await.unwrap().failed.is_some());
    pass(&cloud, 32, &both, &[&one]).await;
    assert!(cloud.note(&mod_key("a")).is_none());
}
