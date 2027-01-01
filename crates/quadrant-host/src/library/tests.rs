use std::future::Future;

use quadrant_core::{
    favorites::{Favorite, Favorites},
    modpacks::items::PackItem,
    ports::SecretStore as _,
    providers::Project,
    settings::Values,
};

use serde_json::json;

use super::*;
use crate::testing::{CLOUD_PACK, FakeLibrary, Fixture, PACK, named_mod};

fn write(host: &QuadrantHost, text: &str) {
    let change = |note: &mut quadrant_core::models::Note| note.text = text.into();
    host.change_note(PACK, None, change).unwrap();
}

fn like(values: &mut Values, id: &str) {
    let favorite = Favorite::new(&Project::from(&named_mod(id)), chrono::Utc::now());
    let mut favorites = Favorites::read(values);
    favorites.add(favorite.unwrap()).unwrap();
    favorites.write(values);
}

fn favorites(host: &QuadrantHost) -> usize {
    Favorites::read(&host.config_values().unwrap())
        .iter()
        .count()
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let wait = async {
        while !is_so() {
            sleep(Duration::from_millis(20)).await;
        }
    };
    in_time(what, wait).await;
}

async fn in_time<T>(what: &str, wait: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(90), wait).await.expect(what)
}

#[tokio::test]
async fn the_background_work_syncs_at_its_start_and_after_each_change() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let host = &fixture.host;
    write(host, "Written before");
    host.start_background_workers().await.unwrap();
    until("the first note", || fake.keys("access") == [CLOUD_PACK]).await;

    let kept = PackItem::of(&named_mod("kept"));
    host.change_note(PACK, Some(&kept), |note| note.text = "Mod".into())
        .unwrap();
    host.change_settings(|values| like(values, "x")).unwrap();
    until("the changes", || fake.keys("access").len() == 3).await;

    // What another computer changed comes with the next one here.
    let mut events = host.subscribe_events();
    fake.api()
        .accounts
        .get_mut("access")
        .unwrap()
        .retain(|(kind, _), _| kind != "favorite");
    host.change_settings(|values| like(values, "y")).unwrap();
    in_time("the news", async {
        while events.recv().await.unwrap() != HostEvent::LibraryChanged {}
    })
    .await;
    assert_eq!(favorites(host), 1);
    host.stop_background_workers().await.unwrap();
}

#[tokio::test]
async fn signing_out_sends_the_last_change_and_the_next_account_gets_nothing_by_itself() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    fake.api()
        .accounts
        .insert("second-access", Default::default());
    fixture.accept_sign_in("second-access");
    let host = &fixture.host;
    let memory = fixture.host.options().data_dir.join("library.json");
    write(host, "Mine");
    host.change_settings(|values| like(values, "x")).unwrap();
    host.sync_library().await.unwrap();
    assert!(memory.exists());

    host.change_settings(|values| like(values, "y")).unwrap();
    host.clear_account_token().await.unwrap();
    assert_eq!(fake.keys("access").len(), 3);
    assert!(memory.exists(), "the same account can come back");

    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    host.sync_library().await.unwrap();
    assert!(!host.setting(&SYNC_LIBRARY).unwrap());
    let state = host.library_state();
    assert_eq!(state.is_there, Some(true));
    assert_eq!(state.why_off, Some(WhyOff::OtherAccount));
    assert!(fake.keys("second-access").is_empty());
    assert_eq!(
        host.place_of_notes(PACK, None).unwrap(),
        NotesPlace::OnlyHere
    );

    host.change_settings(|values| SYNC_LIBRARY.write(values, true))
        .unwrap();
    host.sync_library().await.unwrap();
    assert_eq!(host.library_state().why_off, None);
    assert_eq!(favorites(host), 2);
    assert_eq!(fake.keys("second-access").len(), 3);
    assert_eq!(fake.keys("access").len(), 3);
}

#[tokio::test]
async fn whoever_signs_in_during_a_sync_gets_nothing_of_it() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let host = &fixture.host;
    host.change_settings(|values| like(values, "x")).unwrap();
    let (secrets, config) = (fixture.folders.secrets(), fixture.folders.config.clone());
    fake.api().before = Some(Box::new(move || {
        secrets.set_secret("accountToken", "second-access").unwrap();
        config.set(&LAST_LOGIN, Some("another".into())).unwrap();
    }));
    let error = host.sync_library().await.unwrap_err();
    assert!(is_signed_out(&error));
    assert!(
        !fixture
            .host
            .options()
            .data_dir
            .join("library.json")
            .exists()
    );
    assert!(
        fake.api()
            .asked
            .iter()
            .all(|asked| asked.ends_with(" access"))
    );
}

#[tokio::test]
async fn an_expired_token_is_renewed() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let items = fake.api().accounts.remove("access").unwrap();
    fake.api().accounts.insert("new-access", items);
    fixture.accept_sign_in_with("grant_type=refresh_token", "new-access");
    let host = &fixture.host;
    host.change_settings(|values| like(values, "x")).unwrap();
    host.sync_library().await.unwrap();
    assert_eq!(fake.keys("new-access"), ["modrinth:x"]);
}

#[tokio::test]
async fn the_notes_say_where_they_are() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let host = &fixture.host;
    let place = || host.place_of_notes(PACK, None).unwrap();
    write(host, "Mine");
    host.sync_library().await.unwrap();
    assert_eq!(place(), NotesPlace::Synced);

    // The account leaves the modpack, and then it isn't in Quadrant Sync at all.
    *fixture.cloud.lock().unwrap() = Some(Vec::new());
    fake.api().accounts.get_mut("access").unwrap().clear();
    host.sync_library().await.unwrap();
    assert_eq!(place(), NotesPlace::OnlyHereUntilSynced);
    assert!(fake.keys("access").is_empty());
    *fixture.cloud.lock().unwrap() = Some(vec![CLOUD_PACK]);
    host.sync_library().await.unwrap();
    assert_eq!(place(), NotesPlace::Synced);
    let linked_mod = PackItem::Mod {
        source: quadrant_core::models::ModSource::Online,
        id: "a".into(),
    };
    let of_mod = host.place_of_notes(PACK, Some(&linked_mod)).unwrap();
    assert_eq!(of_mod, NotesPlace::OnlyHere);
    fixture.folders.link(None);
    assert_eq!(place(), NotesPlace::OnlyHereUntilSynced);

    fixture.folders.link(Some(CLOUD_PACK));
    fake.api().is_older = true;
    host.sync_library().await.unwrap();
    assert_eq!(host.library_state().is_there, Some(false));
    assert_eq!(place(), NotesPlace::OnlyHere);
    fake.api().is_older = false;
    host.sync_library().await.unwrap();
    assert_eq!(place(), NotesPlace::Synced);
    fixture.folders.delete_tokens();
    assert_eq!(place(), NotesPlace::OnlyHere);
}

#[tokio::test]
async fn turned_off_nothing_is_asked_and_deleting_all_turns_it_off() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let host = &fixture.host;
    write(host, "Mine");
    host.change_settings(|values| like(values, "x")).unwrap();
    host.sync_library().await.unwrap();
    host.clear_library().await.unwrap();
    assert!(fake.keys("access").is_empty());
    assert!(!host.setting(&SYNC_LIBRARY).unwrap());
    assert_eq!(
        host.place_of_notes(PACK, None).unwrap(),
        NotesPlace::OnlyHere
    );

    fake.api().asked.clear();
    host.sync_library().await.unwrap();
    host.sync_changed_library().await;
    assert!(fake.api().asked.is_empty());
    assert_eq!(favorites(host), 1);

    host.change_settings(|values| SYNC_LIBRARY.write(values, true))
        .unwrap();
    host.sync_changed_library().await;
    assert_eq!(fake.keys("access").len(), 2);
    fake.api().asked.clear();
    host.sync_changed_library().await;
    assert!(fake.api().asked.is_empty(), "nothing was changed");
}

#[tokio::test]
async fn turned_off_the_background_work_only_asks_whether_there_is_a_library() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    let host = &fixture.host;
    write(host, "Mine");
    host.change_settings(|values| SYNC_LIBRARY.write(values, false))
        .unwrap();
    assert_eq!(host.library_state().is_there, None);
    host.start_background_workers().await.unwrap();
    until("the answer", || host.library_state().is_there == Some(true)).await;
    host.stop_background_workers().await.unwrap();
    assert_eq!(fake.api().asked, ["GET access"]);
    assert!(fake.keys("access").is_empty());
}

#[tokio::test]
async fn turning_it_on_while_signed_out_is_no_consent() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    fake.api()
        .accounts
        .insert("second-access", Default::default());
    fixture.accept_sign_in("second-access");
    let host = &fixture.host;
    write(host, "Mine");
    host.sync_library().await.unwrap();
    host.clear_account_token().await.unwrap();
    for on in [false, true] {
        host.change_settings(|values| SYNC_LIBRARY.write(values, on))
            .unwrap();
    }
    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    host.sync_library().await.unwrap();
    assert!(fake.keys("second-access").is_empty());
    assert!(!host.setting(&SYNC_LIBRARY).unwrap());
}

#[tokio::test]
async fn the_same_account_goes_on_after_signing_out_or_turning_it_off() {
    let fixture = Fixture::new();
    let fake = FakeLibrary::on(&fixture.server);
    fixture.accept_sign_in("access");
    let host = &fixture.host;
    let text = async || host.get_modpack(PACK).await.unwrap().notes.pack.text;
    write(host, "Base");
    host.change_settings(|values| like(values, "x")).unwrap();
    host.sync_library().await.unwrap();

    host.clear_account_token().await.unwrap();
    write(host, "Base, edited");
    host.change_settings(|values| Favorites::default().write(values))
        .unwrap();
    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    host.sync_library().await.unwrap();
    assert!(host.setting(&SYNC_LIBRARY).unwrap());
    assert_eq!(
        (text().await.as_str(), favorites(host)),
        ("Base, edited", 0)
    );
    assert_eq!(fake.keys("access").len(), 1);

    let turn = |on| host.change_settings(|values| SYNC_LIBRARY.write(values, on));
    turn(false).unwrap();
    write(host, "Once more");
    turn(true).unwrap();
    host.sync_library().await.unwrap();
    assert_eq!(text().await, "Once more");
}

#[tokio::test]
async fn old_notes_of_deleted_mods_go_while_nobody_is_signed_in() {
    let fixture = Fixture::new();
    let host = &fixture.host;
    host.clear_account_token().await.unwrap();
    let notes = host.pack_dir(PACK).unwrap().path();
    let notes = notes.join(".quadrantNotes.json");
    let of = |id: &str| json!({ "source": named_mod(id).source, "id": id, "text": id });
    let written = json!({ "mods": [of("old"), of("newer"), of("kept")] });
    std::fs::write(&notes, written.to_string()).unwrap();
    host.inner.library.tidy().await;
    let mut seen: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&notes).unwrap()).unwrap();
    for (at, days) in [(0, 30), (1, 29)] {
        seen["mods"][at]["gone"]["seen"][0]["away"] = (days * 24 * 60 * 60).into();
    }
    std::fs::write(&notes, seen.to_string()).unwrap();
    host.start_background_workers().await.unwrap();
    let read = || std::fs::read_to_string(&notes).unwrap();
    until("the old note to go", || !read().contains("old")).await;
    assert!(read().contains("newer") && read().contains("kept"));
    host.stop_background_workers().await.unwrap();
}
