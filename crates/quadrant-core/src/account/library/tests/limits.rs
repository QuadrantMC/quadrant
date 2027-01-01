//! More than an account takes.

use super::*;

#[tokio::test]
async fn what_the_account_cant_take_stays_here() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    let [three, four] = [Computer::new(), Computer::new()];
    for (computer, letter) in [(&one, "a"), (&two, "b"), (&three, "c")] {
        computer.write(None, &letter.repeat(2000), &[]);
    }
    two.write(Some("a"), "Fits", &[]);
    one.sync().await;
    // Two texts below each other are more than one may write, and still fit.
    assert_eq!(two.sync().await.unsent, Unsent::default());
    four.sync().await;
    assert_eq!(four.text(None).len(), 4002);
    for _ in 0..2 {
        let synced = three.sync().await;
        assert_eq!(synced.unsent.too_long, 1);
        assert_eq!(three.text(None).len(), 6004);
        assert!(three.open().notes().pack.is_too_long_to_sync());
        assert_eq!(
            cloud.note(PACK).unwrap()["text"].as_str().unwrap().len(),
            4002
        );
    }
    three.write(None, "Short", &[]);
    assert_eq!(three.sync().await.unsent, Unsent::default());
    one.sync().await;
    assert_eq!(one.text(None), "Short");

    // Fuller than this Quadrant thinks an account can be.
    cloud.with(|kept| kept.room = 3);
    for second in 0..5 {
        one.like(&format!("f{second}"), second);
    }
    one.write(Some("b"), "Still sent", &[]);
    let synced = one.sync().await;
    assert!(synced.unsent.is_full && !synced.is_changed);
    assert_eq!((cloud.favorites().len(), one.favorites().len()), (3, 5));
    assert!(cloud.note(&mod_key("b")).is_some());
    cloud.with(|kept| kept.room = 500);
    assert!(!one.sync().await.unsent.is_full);
    assert_eq!(cloud.favorites().len(), 5);
}

#[tokio::test]
async fn more_favorites_than_an_account_takes_are_all_kept_here() {
    let cloud = Cloud::start();
    let [one, two] = [Computer::new(), Computer::new()];
    for (computer, name) in [(&one, "one"), (&two, "two")] {
        let favorites = (0..300).map(|place| {
            let project = Project::from(&named_mod(&format!("{name}-{place}")));
            let added = DateTime::UNIX_EPOCH + TimeDelta::seconds(place);
            Favorite::new(&project, added).unwrap()
        });
        computer.edit_favorites(|all| all.replace(favorites.collect()));
    }
    one.sync().await;
    let posts = cloud.with(|kept| kept.posts);
    let synced = two.sync().await;
    assert!(synced.unsent.is_full);
    assert_eq!(cloud.with(|kept| kept.posts), posts + 1);
    assert_eq!((cloud.favorites().len(), two.favorites().len()), (500, 600));
    assert!(cloud.favorites().contains(&"modrinth:two-299".into()));
}

#[tokio::test]
async fn a_full_account_isnt_asked_about_everything() {
    let cloud = Cloud::start();
    let computer = Computer::new();
    cloud.with(|kept| kept.room = 3);
    for second in 0..200 {
        computer.like(&format!("f{second}"), second);
    }
    assert!(computer.sync().await.unsent.is_full);
    assert_eq!(cloud.favorites().len(), 3);
    let posts = cloud.with(|kept| kept.posts);
    assert!(posts < 20, "{posts}");
}
