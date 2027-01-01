//! The note of a deleted mod goes after 30 days, and no other.

use super::*;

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
    one.sync().await;
    pass(&cloud, 31, &[], &[]).await;
    two.library.forget().unwrap();
    two.sync().await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(!files(&two).contains("Secret"));
}

#[tokio::test]
async fn a_wrong_clock_deletes_nothing_at_once() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    have_mods(&both, &["b"]);
    pass(&cloud, 3, &both, &both).await;
    let now = cloud.with(|kept| kept.now);
    let years = TimeDelta::days(3650);
    let has = |it: &Computer| files(it).contains("Secret");
    // Far ahead for some days.
    one.tidy(now + years);
    one.tidy(now + years + TimeDelta::days(6));
    one.tidy(now);
    // A date from a clock that was far back.
    two.have_mods(&["a", "b"]);
    two.tidy(now);
    two.have_mods(&["b"]);
    two.tidy(now - years);
    two.tidy(now);
    assert!(has(&one) && has(&two));
    one.tidy(now + years);
    one.tidy(now);
    assert!(has(&one));
    pass(&cloud, 6, &both, &both).await;
    assert!(has(&one) && has(&two));
    pass(&cloud, 14, &both, &both).await;
    assert!(has(&one));

    // In the account only its own clock counts, and a date from the future
    // isn't one.
    let key = ("mod".to_string(), mod_key("a"));
    cloud.with(|kept| {
        let mut value = kept.items[&key].0.clone();
        value["mod"]["since"] = json!(now + years);
        kept.put("mod", &key.1, Some(value));
    });
    pass(&cloud, 29, &both, &both).await;
    assert!(cloud.note(&key.1).is_some());
    pass(&cloud, 3, &both, &both).await;
    assert!(cloud.note(&key.1).is_none());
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
