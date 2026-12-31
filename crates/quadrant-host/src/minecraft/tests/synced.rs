//! Skins on several computers of one Quadrant ID.

use quadrant_core::{
    account::minecraft::{
        skin_image::{SkinImage, SkinModel},
        skins::{Skin, SkinChange, SkinRef, SkinSyncError, SyncedSkins},
    },
    ports::{SecretStore as _, SettingsStore as _},
};

use super::*;
use crate::testing::{FakeSkins, kept_skin, skin};

/// Two computers with the same Quadrant ID.
struct Computers {
    fake: FakeSkins,
    here: Fixture,
    other: (Folders, QuadrantHost),
}

impl Computers {
    fn new() -> Self {
        let here = Fixture::new();
        Self {
            fake: FakeSkins::on(&here.server),
            here,
            other: other_computer(),
        }
    }

    fn here(&self) -> &Minecraft {
        self.here.host.minecraft()
    }

    fn there(&self) -> &Minecraft {
        self.other.1.minecraft()
    }

    /// What another process here does as `second-access` signs in.
    fn someone_else_signs_in(&self) -> impl FnOnce() + Send + 'static {
        let folders = &self.here.folders;
        let library = self.here().skins().clone();
        let (secrets, config) = (folders.secrets(), folders.config.clone());
        move || {
            secrets.set_secret("accountToken", "second-access").unwrap();
            let login = Some("another".to_string());
            config.set(&crate::keyring::LAST_LOGIN, login).unwrap();
            library.forget_players().unwrap();
        }
    }

    /// A skin called "Autumn", which both computers have in the end.
    async fn with_autumn() -> Self {
        let computers = Self::new();
        add(computers.here(), "Autumn", 1);
        start(computers.here(), "Autumn").await;
        sync(computers.there()).await;
        computers.fake.asked();
        computers
    }
}

fn add(minecraft: &Minecraft, name: &str, shade: u8) {
    let image = SkinImage::read(&skin(shade)).unwrap();
    minecraft.skins().add(name, &image, None).unwrap();
}

fn all_of(synced: Result<SyncedSkins, SkinSyncError>) -> SyncedSkins {
    let synced = synced.unwrap();
    assert!(synced.failed.is_none(), "{:?}", synced.failed);
    synced
}

async fn sync(minecraft: &Minecraft) -> SyncedSkins {
    all_of(minecraft.sync_skins().await)
}

async fn start(minecraft: &Minecraft, name: &str) -> SyncedSkins {
    all_of(minecraft.start_syncing_skin(&seen(minecraft, name)).await)
}

/// The skin that is called `name` now.
fn named(minecraft: &Minecraft, name: &str) -> Skin {
    let mut skins = minecraft.skins().list().unwrap().into_iter();
    skins.find(|skin| skin.name() == name).expect(name)
}

fn seen(minecraft: &Minecraft, name: &str) -> SkinRef {
    named(minecraft, name).as_seen()
}

fn delete(minecraft: &Minecraft, name: &str) {
    minecraft.skins().delete(&seen(minecraft, name)).unwrap();
}

fn file(name: &str) -> String {
    format!("{name}.png")
}

fn rename(minecraft: &Minecraft, name: &str, new: &str) {
    let change = SkinChange {
        name: Some(new.to_string()),
        ..SkinChange::default()
    };
    minecraft
        .skins()
        .change(&seen(minecraft, name), change)
        .unwrap();
}

fn set_model(minecraft: &Minecraft, name: &str, model: SkinModel) {
    let change = SkinChange {
        model: Some(model),
        ..SkinChange::default()
    };
    minecraft
        .skins()
        .change(&seen(minecraft, name), change)
        .unwrap();
}

/// The names in the library, and whether each is synced.
fn library(minecraft: &Minecraft) -> Vec<(String, bool)> {
    let skins = minecraft.skins().list().unwrap().into_iter();
    skins
        .map(|skin| (skin.name().to_string(), skin.is_synced))
        .collect()
}

fn has(minecraft: &Minecraft, skins: &[(&str, bool)]) -> bool {
    let library = library(minecraft);
    let library = library
        .iter()
        .map(|(name, synced)| (name.as_str(), *synced));
    library.eq(skins.iter().copied())
}

fn told(fake: &FakeSkins, skins: &[(&str, &str)]) -> bool {
    let told = fake.told();
    let told = told
        .iter()
        .map(|(name, model)| (name.as_str(), model.as_str()));
    told.eq(skins.iter().copied())
}

fn is_signed_out_of(synced: Result<SyncedSkins, SkinSyncError>) -> bool {
    matches!(synced, Err(SkinSyncError::Failed(error)) if is_signed_out(&error))
}

#[tokio::test]
async fn a_synced_skin_is_on_every_computer() {
    let computers = Computers::new();
    let (here, there) = (computers.here(), computers.there());
    add(here, "Autumn", 1);
    set_model(here, "Autumn", SkinModel::Slim);
    add(here, "Mine", 2);
    // Nothing is sent before the user says so.
    assert_eq!(sync(here).await.count, 0);

    let synced = start(here, "Autumn").await;
    assert_eq!(synced.files, ["Autumn.png"]);
    assert_eq!((synced.count, synced.limit), (1, 3));
    assert!(!synced.is_full());
    assert!(has(here, &[("Autumn", true), ("Mine", false)]));

    assert_eq!(sync(there).await.files, ["Autumn.png"]);
    let got = named(there, "Autumn");
    assert_eq!(got.model, SkinModel::Slim);
    assert_eq!(got.image, SkinImage::read(&skin(1)).unwrap());

    // Then both only read the list.
    computers.fake.asked();
    sync(here).await;
    sync(there).await;
    assert_eq!(computers.fake.asked(), ["GET access"; 2]);
}

#[tokio::test]
async fn a_skin_that_both_had_already_keeps_both_names() {
    let computers = Computers::new();
    let (here, there) = (computers.here(), computers.there());
    add(here, "Autumn", 1);
    add(there, "Leaves", 1);
    set_model(there, "Leaves", SkinModel::Slim);
    start(here, "Autumn").await;
    // This one sends its own too, and hears that it is there.
    start(there, "Leaves").await;
    sync(here).await;
    assert!(has(here, &[("Autumn", true)]) && has(there, &[("Leaves", true)]));
    assert!(told(&computers.fake, &[("Autumn", "classic")]));
    let model = named(there, "Leaves").model;
    assert_eq!(model, SkinModel::Classic, "the account's wins");

    // From then on a new name is everywhere.
    rename(there, "Leaves", "Forest");
    sync(there).await;
    sync(here).await;
    assert!(has(here, &[("Forest", true)]));
}

#[tokio::test]
async fn a_change_on_one_computer_reaches_the_other() {
    let computers = Computers::with_autumn().await;
    let (here, there) = (computers.here(), computers.there());
    rename(there, "Autumn", "Winter");
    set_model(there, "Winter", SkinModel::Slim);
    sync(there).await;
    assert_eq!(computers.fake.asked(), ["GET access", "PATCH access"]);
    assert!(told(&computers.fake, &[("Winter", "slim")]));
    sync(here).await;
    assert!(has(here, &[("Winter", true)]));
    let model = named(here, "Winter").model;
    assert_eq!(model, SkinModel::Slim);

    // Changed on both: whoever synced first wins.
    rename(here, "Winter", "Snow");
    rename(there, "Winter", "Ice");
    sync(here).await;
    sync(there).await;
    sync(here).await;
    assert!(has(here, &[("Snow", true)]) && has(there, &[("Snow", true)]));
}

#[tokio::test]
async fn a_name_that_is_different_here_is_no_change() {
    let computers = Computers::new();
    let (here, there) = (computers.here(), computers.there());
    computers.fake.change(|skins| {
        skins.push(kept_skin(&skin(1), "a/b", "classic"));
        skins.push(kept_skin(&skin(2), "Skin", "classic"));
        skins.push(kept_skin(&skin(3), "Skin", "classic"));
    });
    sync(there).await;
    let names = [("a_b", true), ("Skin (2)", true), ("Skin", true)];
    assert!(has(there, &names), "{:?}", library(there));
    computers.fake.change(|skins| {
        skins.pop();
    });

    // A file can have a longer name than the account takes.
    let long = "ї".repeat(70);
    let folder = here.skins().folder().unwrap();
    std::fs::write(folder.join(file(&long)), skin(4)).unwrap();
    start(here, &long).await;
    let cut = "ї".repeat(60);
    let names = [("a/b", "classic"), ("Skin", "classic"), (&cut, "classic")];
    assert!(told(&computers.fake, &names));

    computers.fake.asked();
    for minecraft in [here, there, here, there] {
        sync(minecraft).await;
    }
    // Only the new one is got.
    assert_eq!(computers.fake.asked(), ["GET access"; 5]);
    assert!(library(here).contains(&(long, true)));
}

#[tokio::test]
async fn a_skin_deleted_here_is_an_ordinary_one_elsewhere() {
    let computers = Computers::with_autumn().await;
    let (here, there) = (computers.here(), computers.there());
    delete(here, "Autumn");
    assert_eq!(sync(here).await.count, 0);
    assert!(computers.fake.told().is_empty() && has(here, &[]));
    assert!(sync(there).await.files.is_empty());
    assert!(has(there, &[("Autumn", false)]));
    sync(here).await;
    assert!(has(here, &[]), "it doesn't come back");
}

#[tokio::test]
async fn a_skin_deleted_on_the_website_stays_on_the_computers() {
    let computers = Computers::with_autumn().await;
    computers.fake.change(Vec::clear);
    for minecraft in [computers.here(), computers.there()] {
        assert_eq!(sync(minecraft).await.count, 0);
        assert!(has(minecraft, &[("Autumn", false)]));
        sync(minecraft).await;
    }
    assert!(computers.fake.told().is_empty());
}

#[tokio::test]
async fn a_skin_that_is_no_longer_synced_stays_everywhere() {
    let computers = Computers::with_autumn().await;
    let (here, there) = (computers.here(), computers.there());
    let synced = all_of(here.stop_syncing_skin(&seen(here, "Autumn").id).await);
    assert!(synced.files.is_empty() && synced.count == 0);
    sync(there).await;
    for minecraft in [here, there] {
        assert!(has(minecraft, &[("Autumn", false)]));
    }
    // And again, which changes nothing.
    all_of(here.stop_syncing_skin(&seen(here, "Autumn").id).await);
    start(there, "Autumn").await;
    assert_eq!(sync(here).await.files, ["Autumn.png"]);
}

#[tokio::test]
async fn files_changed_by_hand_are_known_by_their_pictures() {
    let computers = Computers::with_autumn().await;
    let (here, there) = (computers.here(), computers.there());
    set_model(here, "Autumn", SkinModel::Slim);
    sync(here).await;
    let folder = here.skins().folder().unwrap().to_path_buf();

    // Renamed: the model is still the one that was chosen.
    std::fs::rename(folder.join("Autumn.png"), folder.join("Winter.png")).unwrap();
    sync(here).await;
    assert!(told(&computers.fake, &[("Winter", "slim")]));
    let model = named(here, "Winter").model;
    assert_eq!(model, SkinModel::Slim);

    // Another picture: that is another skin, and the synced one comes back.
    std::fs::write(folder.join("Winter.png"), skin(5)).unwrap();
    sync(here).await;
    assert!(has(here, &[("Winter (2)", true), ("Winter", false)]));
    // Gone from the folder: it comes back as well.
    std::fs::remove_file(folder.join("Winter (2).png")).unwrap();
    sync(here).await;
    assert!(has(here, &[("Winter (2)", true), ("Winter", false)]));

    sync(there).await;
    assert!(has(there, &[("Winter", true)]));
    assert!(told(&computers.fake, &[("Winter", "slim")]));
}

#[tokio::test]
async fn no_more_skins_are_synced_than_the_account_may_have() {
    let computers = Computers::new();
    let here = computers.here();
    for (name, shade) in [("A", 1), ("B", 2), ("C", 3), ("D", 4)] {
        add(here, name, shade);
    }
    for name in ["A", "B"] {
        start(here, name).await;
    }
    assert!(start(here, "C").await.is_full());
    let refused = here.start_syncing_skin(&seen(here, "D")).await;
    assert!(matches!(refused, Err(SkinSyncError::LimitReached(3))));
    assert_eq!(library(here).last(), Some(&("D".to_string(), false)));

    // One that was deleted here a moment ago takes no place.
    delete(here, "A");
    let synced = start(here, "D").await;
    assert_eq!(synced.files, ["B.png", "C.png", "D.png"]);

    // With a lower limit than it has, everything else still works.
    let set = |limit| {
        let mut api = computers.fake.api();
        api.accounts.get_mut("access").unwrap().limit = limit;
    };
    set(1);
    rename(here, "B", "E");
    let synced = sync(here).await;
    assert_eq!((synced.count, synced.limit), (3, 1));
    assert_eq!(computers.fake.told()[0].0, "E");
    assert_eq!(sync(computers.there()).await.files.len(), 3);
}

#[tokio::test]
async fn what_was_done_offline_is_made_up_for() {
    let computers = Computers::with_autumn().await;
    let (here, there) = (computers.here(), computers.there());
    add(here, "Spring", 2);
    start(here, "Spring").await;
    sync(there).await;

    computers.fake.api().is_down = true;
    assert!(matches!(
        here.sync_skins().await,
        Err(SkinSyncError::Failed(_))
    ));
    delete(here, "Autumn");
    rename(here, "Spring", "May");
    assert!(here.sync_skins().await.is_err());
    assert!(has(here, &[("May", true)]), "it is known without a network");
    assert!(here.stop_syncing_skin(&seen(here, "May").id).await.is_err());
    assert!(has(here, &[("May", true)]));

    computers.fake.api().is_down = false;
    sync(here).await;
    assert!(told(&computers.fake, &[("May", "classic")]));
    sync(there).await;
    assert!(has(there, &[("Autumn", false), ("May", true)]));
}

#[tokio::test]
async fn an_older_api_is_no_failure() {
    let computers = Computers::new();
    let here = computers.here();
    add(here, "Autumn", 1);
    computers.fake.api().is_older = true;
    for synced in [
        here.sync_skins().await,
        here.start_syncing_skin(&seen(here, "Autumn")).await,
        here.stop_syncing_skin(&seen(here, "Autumn").id).await,
    ] {
        assert!(matches!(synced, Err(SkinSyncError::Unavailable)));
    }
}

#[tokio::test]
async fn another_account_starts_with_what_it_has() {
    let computers = Computers::with_autumn().await;
    let here = computers.here();
    computers.fake.add_account("second-access");
    computers
        .fake
        .give("second-access", kept_skin(&skin(1), "Leaves", "classic"));
    computers.here.accept_sign_in("second-access");
    delete(here, "Autumn");
    add(here, "Autumn", 1);
    add(here, "Mine", 2);

    let host = &computers.here.host;
    host.clear_account_token().await.unwrap();
    assert!(has(here, &[("Autumn", false), ("Mine", false)]));
    assert!(is_signed_out_of(here.sync_skins().await));
    computers.fake.asked();
    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    let synced = start(here, "Mine").await;
    assert_eq!(synced.files, ["Autumn.png", "Mine.png"]);
    let asked = computers.fake.asked();
    assert!(asked.iter().all(|asked| asked.ends_with("second-access")));
    let api = computers.fake.api();
    let theirs = [("Leaves", "classic"), ("Mine", "classic")];
    assert_eq!(api.accounts["second-access"].told(), theirs);
}

#[tokio::test]
async fn a_sync_ends_when_somebody_else_signs_in() {
    let computers = Computers::new();
    let here = computers.here();
    computers.fake.add_account("second-access");
    computers.here.accept_sign_in("second-access");
    let of = |shade: u8, name| kept_skin(&skin(shade), name, "classic");
    computers.fake.change(|skins| {
        skins.extend([of(1, "A"), of(2, "B")]);
    });
    // While the first picture is on its way. The second GET is the first
    // picture.
    let sign_in = computers.someone_else_signs_in();
    let at_picture = move |api: &mut crate::testing::SkinsApi| {
        api.before = Some(("GET", Box::new(move |_| sign_in())));
    };
    computers.fake.api().before = Some(("GET", Box::new(at_picture)));

    assert!(is_signed_out_of(here.sync_skins().await));
    assert!(has(here, &[]));
    let asked = computers.fake.asked();
    assert!(asked.iter().all(|asked| asked == "GET access"), "{asked:?}");
    // The next one is about the other account.
    add(here, "Mine", 3);
    assert_eq!(start(here, "Mine").await.files, ["Mine.png"]);
    let api = computers.fake.api();
    assert_eq!(api.accounts["second-access"].told(), [("Mine", "classic")]);
    assert_eq!(api.accounts["access"].skins.len(), 2);
}

#[tokio::test]
async fn what_waits_for_a_sync_is_not_done_for_somebody_else() {
    let computers = Computers::new();
    let here = computers.here();
    computers.fake.add_account("second-access");
    computers.here.accept_sign_in("second-access");
    add(here, "Mine", 1);
    let sign_in = computers.someone_else_signs_in();
    computers.fake.api().before = Some(("GET", Box::new(move |_| sign_in())));

    let mine = seen(here, "Mine");
    let (synced, started) = futures::join!(here.sync_skins(), here.start_syncing_skin(&mine));
    assert!(is_signed_out_of(synced) && is_signed_out_of(started));
    assert!(has(here, &[("Mine", false)]));
    let api = computers.fake.api();
    assert!(
        api.accounts
            .values()
            .all(|account| account.skins.is_empty())
    );
}

#[tokio::test]
async fn a_token_that_ran_out_is_renewed_once() {
    let computers = Computers::with_autumn().await;
    let here = computers.here();
    add(here, "Mine", 2);
    // The account goes on under the new token.
    {
        let mut api = computers.fake.api();
        let account = api.accounts.remove("access").unwrap();
        api.accounts.insert("second-access", account);
    }
    computers.here.accept_sign_in("second-access");
    let synced = start(here, "Mine").await;
    assert_eq!(synced.files, ["Autumn.png", "Mine.png"]);
}

#[tokio::test]
async fn syncs_wait_for_each_other() {
    let computers = Computers::new();
    let here = computers.here();
    for (name, shade) in [("A", 1), ("B", 2), ("C", 3)] {
        add(here, name, shade);
    }
    let seen = ["A", "B", "C"].map(|name| seen(here, name));
    let started = futures::future::join_all(seen.iter().map(|seen| here.start_syncing_skin(seen)));
    let synced: Vec<_> = started.await.into_iter().map(all_of).collect();
    assert_eq!(
        synced.iter().map(|synced| synced.count).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

/// A sync gives the skin that was called "Autumn" another name, and that name to
/// a new one. What was asked for before it is about the skin that was seen.
#[tokio::test]
async fn a_sync_that_swaps_names_changes_nothing_of_what_was_asked_for() {
    let computers = Computers::with_autumn().await;
    let here = computers.here();
    add(here, "Mine", 2);
    let (autumn, mine) = (seen(here, "Autumn"), seen(here, "Mine"));
    computers.fake.change(|skins| {
        skins[0].name = "Autumn old".into();
        skins.push(kept_skin(&skin(7), "Autumn", "classic"));
    });
    let (synced, stopped) = futures::join!(here.sync_skins(), here.stop_syncing_skin(&autumn.id));
    all_of(synced);
    assert_eq!(all_of(stopped).files, ["Autumn.png"]);
    let names = [("Autumn old", false), ("Autumn", true), ("Mine", false)];
    assert!(has(here, &names), "{:?}", library(here));
    assert_eq!(seen(here, "Autumn old").id, autumn.id);
    assert!(told(&computers.fake, &[("Autumn", "classic")]));

    // The one that is asked for has another name by then, which is sent.
    rename(here, "Mine", "Yours");
    add(here, "Mine", 3);
    all_of(here.start_syncing_skin(&mine).await);
    let expected = [("Autumn", "classic"), ("Yours", "classic")];
    assert!(told(&computers.fake, &expected));
}

/// Computers whose first one deleted "Autumn" while it couldn't be told.
async fn with_autumn_deleted_offline() -> Computers {
    let computers = Computers::with_autumn().await;
    let here = computers.here();
    computers.fake.api().is_down = true;
    delete(here, "Autumn");
    assert!(here.sync_skins().await.is_err());
    computers.fake.api().is_down = false;
    computers.fake.asked();
    computers
}

#[tokio::test]
async fn signing_out_first_deletes_what_was_deleted_offline() {
    let computers = with_autumn_deleted_offline().await;
    let host = &computers.here.host;
    host.clear_account_token().await.unwrap();
    assert!(computers.fake.told().is_empty());
    assert_eq!(computers.fake.asked(), ["GET access", "DELETE access"]);

    computers.here.accept_sign_in("access");
    host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    sync(computers.here()).await;
    assert!(has(computers.here(), &[]), "it doesn't come back");
    // With nothing to delete, nothing is asked.
    computers.fake.asked();
    host.clear_account_token().await.unwrap();
    assert!(computers.fake.asked().is_empty());
}

#[tokio::test]
async fn signing_out_with_a_token_that_ran_out_deletes_it_too() {
    let computers = with_autumn_deleted_offline().await;
    {
        let mut api = computers.fake.api();
        let account = api.accounts.remove("access").unwrap();
        api.accounts.insert("second-access", account);
    }
    computers.here.accept_sign_in("second-access");
    computers.here.host.clear_account_token().await.unwrap();
    let api = computers.fake.api();
    assert!(api.accounts["second-access"].skins.is_empty());
}

#[tokio::test]
async fn signing_out_works_while_the_account_cant_be_reached() {
    let computers = with_autumn_deleted_offline().await;
    computers.fake.api().is_down = true;
    let host = &computers.here.host;
    host.clear_account_token().await.unwrap();
    assert!(is_signed_out_of(computers.here().sync_skins().await));
    assert!(told(&computers.fake, &[("Autumn", "classic")]));
}

#[tokio::test]
async fn a_server_that_never_answers_doesnt_keep_anybody_signed_in() {
    let computers = with_autumn_deleted_offline().await;
    // Takes connections and says nothing.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    unsafe { std::env::set_var("QUADRANT_API_BASE_URL", url) };
    let sent = computers.here().send_deleted_skins();
    let limit = std::time::Duration::from_secs(20);
    assert!(tokio::time::timeout(limit, sent).await.is_ok());
}

/// The same picture can be another account's too, which deleted nothing.
#[tokio::test]
async fn signing_out_deletes_nothing_of_another_account() {
    let computers = with_autumn_deleted_offline().await;
    computers.fake.add_account("second-access");
    computers
        .fake
        .give("second-access", kept_skin(&skin(1), "Autumn", "classic"));
    // Another process signed in, and this one hasn't noticed.
    computers.here.folders.store_tokens("second-access");
    computers.here.host.clear_account_token().await.unwrap();
    let api = computers.fake.api();
    assert_eq!(api.accounts["second-access"].skins.len(), 1);
}
