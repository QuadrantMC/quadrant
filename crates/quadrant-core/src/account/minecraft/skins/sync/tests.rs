//! What can come between the steps of a sync. quadrant-host's tests have whole
//! syncs, against an account that several computers share.

use httpmock::{
    HttpMockResponse,
    Method::{DELETE, GET, PATCH, POST},
    Mock,
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::account::{
    client::testing::{Api, MemorySecrets, client},
    minecraft::{
        cloud_skins::tests::image,
        skin_image::{SkinImage, SkinModel},
    },
};

fn library() -> (TempDir, Skins) {
    let dir = tempfile::tempdir().unwrap();
    let skins = Skins::new(dir.path());
    (dir, skins)
}

fn at(image: &SkinImage) -> String {
    let id = serde_json::to_value(SkinId::of(image)).unwrap();
    format!("/quadrant/skins/{}", id.as_str().unwrap())
}

fn skin(red: u8, name: &str) -> Value {
    json!({ "id": SkinId::of(&image(red)), "name": name, "model": "classic" })
}

fn serve_list<'a>(api: &'a Api, account: &str, skins: Value) -> Mock<'a> {
    api.mock(|when, then| {
        when.method(GET).path("/quadrant/skins");
        then.status(200)
            .json_body(json!({ "account_id": account, "limit": 3, "skins": skins }));
    })
}

/// Answers a request about a skin with `answer`, after what `meanwhile` does.
fn answer_after<'a>(
    api: &'a Api,
    method: httpmock::Method,
    red: u8,
    meanwhile: impl Fn() + Send + Sync + 'static,
    answer: Vec<u8>,
) -> Mock<'a> {
    api.mock(|when, then| {
        when.method(method).path(at(&image(red)));
        then.respond_with(move |_| {
            meanwhile();
            HttpMockResponse::builder()
                .status(200)
                .body(answer.clone())
                .build()
        });
    })
}

async fn sync(skins: &Skins) -> Result<SyncedSkins, SkinSyncError> {
    let account = client(&MemorySecrets::signed_in()).pinned().unwrap();
    skins.sync(&account, SyncChange::Nothing, || true).await
}

fn rename(skins: &Skins, file: &str, name: &str) {
    let change = SkinChange {
        name: Some(name.to_string()),
        ..SkinChange::default()
    };
    skins.change(&seen(skins, file), change).unwrap();
}

/// The skin in `file` as it is now.
fn seen(skins: &Skins, file: &str) -> SkinRef {
    let skins = skins.list().unwrap();
    let skin = skins.iter().find(|skin| skin.file == file);
    skin.expect(file).as_seen()
}

fn delete(skins: &Skins, file: &str) {
    skins.delete(&seen(skins, file)).unwrap();
}

fn is_signed_out_of(result: Result<SyncedSkins, SkinSyncError>) -> bool {
    matches!(result, Err(SkinSyncError::Failed(error)) if is_signed_out(&error))
}

/// A library with skin 1, which is linked as "Autumn".
async fn linked(api: &Api) -> (TempDir, Skins) {
    let (dir, skins) = library();
    skins.add("Autumn", &image(1), None).unwrap();
    let mut list = serve_list(api, "user-1", json!([skin(1, "Autumn")]));
    assert_eq!(sync(&skins).await.unwrap().files, ["Autumn.png"]);
    list.delete();
    (dir, skins)
}

#[tokio::test]
async fn a_skin_that_is_deleted_while_its_name_is_sent_stays_deleted() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    let _list = serve_list(&api, "user-1", json!([skin(1, "Autumn")]));
    rename(&skins, "Autumn.png", "Winter");
    let library = skins.clone();
    let answer = serde_json::to_vec(&skin(1, "Winter")).unwrap();
    let delete = move || self::delete(&library, "Winter.png");
    answer_after(&api, PATCH, 1, delete, answer);

    let synced = sync(&skins).await.unwrap();
    assert!(synced.files.is_empty() && synced.failed.is_none());

    let deleted = api.mock(|when, then| {
        when.method(DELETE).path(at(&image(1)));
        then.status(204);
    });
    let synced = sync(&skins).await.unwrap();
    deleted.assert();
    assert_eq!(synced.count, 0);
    assert!(skins.list().unwrap().is_empty());
    assert!(skins.index().unwrap().cloud.removed.is_empty());
}

#[tokio::test]
async fn a_name_that_changes_again_while_it_is_sent_is_sent_next_time() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    let mut list = serve_list(&api, "user-1", json!([skin(1, "Autumn")]));
    rename(&skins, "Autumn.png", "Winter");
    let library = skins.clone();
    let answer = serde_json::to_vec(&skin(1, "Winter")).unwrap();
    let again = move || rename(&library, "Winter.png", "Spring");
    let mut sent = answer_after(&api, PATCH, 1, again, answer);
    sync(&skins).await.unwrap();
    sent.assert();
    sent.delete();
    list.delete();

    serve_list(&api, "user-1", json!([skin(1, "Winter")]));
    let sent = api.mock(|when, then| {
        when.method(PATCH)
            .path(at(&image(1)))
            .json_body(json!({ "name": "Spring" }));
        then.status(200).json_body(skin(1, "Spring"));
    });
    assert_eq!(sync(&skins).await.unwrap().files, ["Spring.png"]);
    sent.assert();
}

#[tokio::test]
async fn nothing_is_kept_after_a_sign_out() {
    let api = Api::start();
    let (_dir, skins) = library();
    serve_list(&api, "user-1", json!([skin(1, "Autumn")]));
    let account = client(&MemorySecrets::signed_in()).pinned().unwrap();
    let over = skins.sync(&account, SyncChange::Nothing, || false).await;
    assert!(is_signed_out_of(over));
    assert!(skins.index().unwrap().cloud.is_empty());

    let library = skins.clone();
    let sign_out = move || library.forget_players().unwrap();
    answer_after(&api, GET, 1, sign_out, image(1).to_png().unwrap());
    assert!(is_signed_out_of(sync(&skins).await));
    assert!(skins.list().unwrap().is_empty());
    assert!(skins.index().unwrap().cloud.is_empty());
}

#[tokio::test]
async fn a_picture_that_cant_be_had_stops_no_other() {
    let api = Api::start();
    let (_dir, skins) = library();
    let list = json!([skin(1, "Broken"), skin(2, "Gone"), skin(3, "Fine")]);
    serve_list(&api, "user-1", list);
    api.mock(|when, then| {
        when.method(GET).path(at(&image(1)));
        then.status(500);
    });
    api.mock(|when, then| {
        when.method(GET).path(at(&image(2)));
        then.status(404)
            .header("x-quadrant-error-code", "skin_not_found");
    });
    answer_after(&api, GET, 3, || {}, image(3).to_png().unwrap());

    let synced = sync(&skins).await.unwrap();
    assert_eq!(synced.files, ["Fine.png"]);
    assert_eq!((synced.count, synced.limit), (3, 3));
    let failed = synced.failed.unwrap();
    assert_eq!(failed.downcast_ref(), Some(&ErrorCode::Server));
}

#[tokio::test]
async fn being_told_to_slow_down_ends_a_sync() {
    let api = Api::start();
    let (_dir, skins) = library();
    serve_list(&api, "user-1", json!([skin(1, "A"), skin(2, "B")]));
    let refused = api.mock(|when, then| {
        when.method(GET).path_includes("/quadrant/skins/");
        then.status(429);
    });
    let failed = sync(&skins).await.unwrap().failed.unwrap();
    assert_eq!(failed.downcast_ref(), Some(&ErrorCode::RateLimited));
    refused.assert_calls(1);
}

#[tokio::test]
async fn what_was_deleted_here_makes_room_first() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    delete(&skins, "Autumn.png");
    skins.add("New", &image(2), None).unwrap();
    serve_list(&api, "user-1", json!([skin(1, "Autumn")]));
    let deleted = api.mock(|when, then| {
        when.method(DELETE).path(at(&image(1)));
        then.status(204);
    });
    let account = client(&MemorySecrets::signed_in()).pinned().unwrap();
    let start = || SyncChange::Start(seen(&skins, "New.png"));

    let mut full = api.mock(|when, then| {
        when.method(POST).path("/quadrant/skins");
        then.status(409)
            .header("x-quadrant-error-code", "skin_limit_reached")
            .body("You can sync at most 3 skins. Delete one first.");
    });
    let refused = skins.sync(&account, start(), || true).await;
    assert!(matches!(refused, Err(SkinSyncError::LimitReached(3))));
    deleted.assert();
    full.delete();

    api.mock(|when, then| {
        when.method(POST).path("/quadrant/skins");
        then.status(201).json_body(skin(2, "New"));
    });
    let synced = skins.sync(&account, start(), || true).await.unwrap();
    assert_eq!(synced.files, ["New.png"]);
}

#[tokio::test]
async fn only_a_picture_that_is_in_no_other_file_was_deleted() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    let folder = skins.folder().unwrap();
    std::fs::copy(folder.join("Autumn.png"), folder.join("Copy.png")).unwrap();
    let synced = |skins: &Skins| {
        let skins = skins.list().unwrap().into_iter();
        let synced = skins.filter(|skin| skin.is_synced);
        synced.map(|skin| skin.file).collect::<Vec<_>>()
    };
    assert_eq!(synced(&skins), ["Autumn.png", "Copy.png"]);
    delete(&skins, "Autumn.png");
    assert_eq!(synced(&skins), ["Copy.png"]);
    assert!(skins.index().unwrap().cloud.removed.is_empty());
    delete(&skins, "Copy.png");
    assert_eq!(skins.index().unwrap().cloud.removed.len(), 1);

    // One that isn't synced leaves no trace.
    skins
        .add("Other", &image(2), Some(SkinModel::Slim))
        .unwrap();
    delete(&skins, "Other.png");
    assert_eq!(skins.index().unwrap().cloud.removed.len(), 1);
}

#[test]
fn a_failure_keeps_its_code_and_the_number() {
    let error = anyhow::Error::from(SkinSyncError::LimitReached(5));
    assert_eq!(error.downcast_ref(), Some(&ErrorCode::SkinLimitReached));
    assert!(format!("{error:#}").contains("up to 5 skins"));
    let older = anyhow::Error::from(ErrorCode::SkinSyncUnavailable).context("while asking");
    assert!(matches!(older.into(), SkinSyncError::Unavailable));
}

/// A file has a longer name while it is written, which has to fit too.
#[tokio::test]
async fn a_skin_with_the_longest_name_arrives() {
    let api = Api::start();
    let (_dir, skins) = library();
    let name = "\u{1f98a}".repeat(60);
    serve_list(&api, "user-1", json!([skin(1, &name)]));
    let got = answer_after(&api, GET, 1, || {}, image(1).to_png().unwrap());
    for _ in 0..2 {
        let synced = sync(&skins).await.unwrap();
        assert!(synced.failed.is_none(), "{:?}", synced.failed);
        assert_eq!(synced.files.len(), 1);
    }
    got.assert_calls(1);
}

/// `quadrantmc` syncs a skin while the app waits for the account's list, which
/// doesn't have it yet.
#[tokio::test]
async fn what_another_process_links_meanwhile_stays_linked() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    skins.add("New", &image(2), None).unwrap();
    let other = skins.clone();
    let mut list = api.mock(|when, then| {
        when.method(GET).path("/quadrant/skins");
        then.respond_with(move |_| {
            let there = serde_json::from_value(skin(2, "New")).unwrap();
            let link = |index: &mut Index| {
                let link = Link::new(&there, "New.png");
                index.cloud.links.insert(there.id.clone(), link);
                Ok(())
            };
            other.edit_index(link).unwrap();
            let nothing = json!({ "account_id": "user-1", "limit": 3, "skins": [] });
            HttpMockResponse::builder()
                .status(200)
                .body(nothing.to_string())
                .build()
        });
    });
    // The one that was known before is gone, and that counts.
    assert_eq!(sync(&skins).await.unwrap().files, ["New.png"]);
    list.delete();

    // So deleting it deletes the account's too.
    delete(&skins, "New.png");
    serve_list(&api, "user-1", json!([skin(2, "New")]));
    let deleted = api.mock(|when, then| {
        when.method(DELETE).path(at(&image(2)));
        then.status(204);
    });
    sync(&skins).await.unwrap();
    deleted.assert();
}

#[tokio::test]
async fn a_skin_that_is_added_again_is_the_users_to_sync() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    delete(&skins, "Autumn.png");
    skins.add("Autumn", &image(1), None).unwrap();
    serve_list(&api, "user-1", json!([skin(1, "Autumn")]));
    let deleted = api.mock(|when, then| {
        when.method(DELETE);
        then.status(204);
    });
    let account = client(&MemorySecrets::signed_in()).pinned().unwrap();
    let start = SyncChange::Start(seen(&skins, "Autumn.png"));
    let synced = skins.sync(&account, start, || true).await.unwrap();
    assert_eq!(synced.files, ["Autumn.png"]);
    deleted.assert_calls(0);
}

/// As after another process signed in, before this one noticed.
#[tokio::test]
async fn what_is_remembered_of_another_account_doesnt_count() {
    let api = Api::start();
    let (_dir, skins) = linked(&api).await;
    skins.add("Gone", &image(2), None).unwrap();
    skins
        .edit_index(|index| {
            index.cloud.removed.insert(SkinId::of(&image(2)));
            Ok(())
        })
        .unwrap();
    // This one has both, and called the first one something else long ago.
    let list = json!([skin(1, "Leaves"), skin(2, "Gone")]);
    serve_list(&api, "user-2", list);
    let changed = api.mock(|when, then| {
        when.is_true(|request| request.method_str() != "GET");
        then.status(204);
    });
    let synced = sync(&skins).await.unwrap();
    assert!(synced.failed.is_none(), "{:?}", synced.failed);
    // Both are linked as they are, which leaves the names.
    assert_eq!(synced.files, ["Autumn.png", "Gone.png"]);
    changed.assert_calls(0);
    let cloud = skins.index().unwrap().cloud;
    assert_eq!(cloud.account, "user-2");
    assert!(cloud.removed.is_empty());
}
