//! What counts as time for the note of a deleted mod, and when its time begins
//! anew.

use super::{
    expired::{files, have_mods, pass, posts, two_with},
    memory::digest_of,
    *,
};
use crate::{
    models::quadrant_version,
    modpacks::items::{PackItem, delete_mods},
};

#[tokio::test]
async fn an_edit_elsewhere_changes_nothing_about_the_time_here() {
    let (cloud, one, two) = two_with("Secret").await;
    let both = [&one, &two];
    one.have_mods(&["b"]);
    pass(&cloud, 20, &both, &both).await;
    let before = posts(&cloud);
    two.write(Some("a"), "Edited", &[]);
    pass(&cloud, 2, &both, &both).await;
    assert!(files(&one).contains("Edited"));
    assert_eq!(posts(&cloud), before + 1, "nobody asks again");
    pass(&cloud, 10, &both, &both).await;
    assert!(!files(&one).contains("Edited"));
    assert_eq!(two.text(Some("a")), "Edited");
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
async fn who_hears_of_a_deletion_a_little_later_doesnt_ask() {
    let (cloud, one, two) = two_with("Secret").await;
    have_mods(&[&one, &two], &["b"]);
    let minutes = |minutes| {
        cloud.with(|kept| {
            kept.now += TimeDelta::minutes(minutes);
            kept.now
        })
    };
    one.tidy(minutes(0));
    one.sync().await;
    let before = posts(&cloud);
    two.tidy(minutes(30));
    two.sync().await;
    two.tidy(minutes(10));
    two.sync().await;
    assert_eq!(posts(&cloud), before);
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
    // Nor does it begin anew with one.
    edit(&manifest, &|it| it["quadrantVersion"] = "27".into());
    pass(&cloud, 20, &[&one], &[]).await;
    one.open().note(|_| Ok(())).unwrap();
    pass(&cloud, 10, &[&one], &[]).await;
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
async fn who_asked_is_bound_by_it_however_little_time_it_saw() {
    let (cloud, one, _two) = two_with("Secret").await;
    one.have_mods(&["b"]);
    pass(&cloud, 1, &[&one], &[&one]).await;
    // It is off, and then sees no more than a week of that.
    pass(&cloud, 31, &[], &[]).await;
    pass(&cloud, 1, &[&one], &[&one]).await;
    assert!(cloud.note(&mod_key("a")).is_none());
    assert!(!files(&one).contains("Secret"));
}

/// As a program does that doesn't look at the notes.
fn write_manifest(computer: &Computer, ids: &[&str], at: DateTime<Utc>) {
    computer.have_mods(ids);
    let file = std::fs::File::options();
    let path = computer.pack().join("modConfigV2.json");
    let file = file.clone().write(true).open(path).unwrap();
    file.set_modified(at.into()).unwrap();
}

#[tokio::test]
async fn the_same_older_quadrant_can_have_had_the_mod_back() {
    let (cloud, one, _two) = two_with("Secret").await;
    let now = || cloud.with(|kept| kept.now);
    write_manifest(&one, &["b"], now());
    pass(&cloud, 25, &[&one], &[&one]).await;
    let before = posts(&cloud);
    // Back and gone again, which leaves the same text.
    write_manifest(&one, &["a", "b"], now());
    write_manifest(&one, &["b"], now() + TimeDelta::seconds(9));
    pass(&cloud, 1, &[&one], &[&one]).await;
    assert_eq!(posts(&cloud), before + 1, "it asks anew");
    pass(&cloud, 28, &[&one], &[&one]).await;
    assert!(files(&one).contains("Secret") && cloud.note(&mod_key("a")).is_some());
    pass(&cloud, 4, &[&one], &[&one]).await;
    assert!(!files(&one).contains("Secret") && cloud.note(&mod_key("a")).is_none());
}

#[tokio::test]
async fn an_install_doesnt_hide_that_an_older_quadrant_had_the_mod_back() {
    let (cloud, one, _two) = two_with("Secret").await;
    let now = || cloud.with(|kept| kept.now);
    write_manifest(&one, &["b"], now());
    pass(&cloud, 25, &[&one], &[]).await;
    write_manifest(&one, &["b"], now() + TimeDelta::seconds(9));
    let (pack, b) = (one.open(), [named_mod("b")]);
    let lock = pack.lock().unwrap();
    pack.carry_rules(&lock, &b, &b).unwrap();
    drop(lock);
    // As the install writes it then.
    pack.edit(|_| Ok(())).unwrap();
    pass(&cloud, 28, &[&one], &[]).await;
    assert!(files(&one).contains("Secret"));
    pass(&cloud, 4, &[&one], &[]).await;
    assert!(!files(&one).contains("Secret"));
}

#[tokio::test]
async fn a_clock_that_is_wrong_every_day_takes_a_week_off_at_most() {
    let empty = |_| DateTime::UNIX_EPOCH + TimeDelta::minutes(1);
    let slow = |now| now - TimeDelta::seconds(2);
    let ahead = |now| now + TimeDelta::days(3650);
    let wrong: [(&dyn Fn(DateTime<Utc>) -> DateTime<Utc>, usize); 3] =
        [(&empty, 29), (&slow, 29), (&ahead, 21)];
    for (wrong, days) in wrong {
        let (cloud, one, _two) = two_with("Secret").await;
        one.have_mods(&["b"]);
        one.tidy(cloud.with(|kept| kept.now));
        let pass_days = async |days| {
            for _ in 0..days {
                let now = cloud.with(|kept| kept.now);
                one.tidy(wrong(now));
                one.tidy(wrong(now) + TimeDelta::minutes(5));
                one.tidy(now + TimeDelta::hours(1));
                pass(&cloud, 1, &[&one], &[]).await;
            }
        };
        pass_days(days).await;
        assert!(files(&one).contains("Secret"));
        pass_days(3).await;
        assert!(!files(&one).contains("Secret"));
    }
}

#[tokio::test]
async fn an_update_after_a_change_doesnt_begin_anew() {
    for change in 0..3 {
        let (cloud, one, _two) = two_with("Secret").await;
        one.have_mods(&["b"]);
        pass(&cloud, 20, &[&one], &[&one]).await;
        match change {
            0 => one.open().note(|_| Ok(())).unwrap(),
            1 => one.open().edit_or_create(|_| Ok(())).unwrap(),
            _ => delete_mods(&one.open(), &[PackItem::of(&named_mod("b"))]).unwrap(),
        }
        let manifest = one.open().manifest().unwrap().unwrap();
        assert_eq!(manifest.quadrant_version, quadrant_version());
        // Nobody looked since, and then there is a later version.
        for file in ["modConfigV2.json", NOTES] {
            let path = one.pack().join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.replace(&quadrant_version(), "27.1.1-preview.13");
            std::fs::write(path, text).unwrap();
        }
        let before = posts(&cloud);
        pass(&cloud, 1, &[&one], &[&one]).await;
        let about_b = usize::from(change == 2);
        assert_eq!(posts(&cloud), before + about_b, "nobody asks again");
        pass(&cloud, 11, &[&one], &[]).await;
        assert!(!files(&one).contains("Secret"));
    }
}
