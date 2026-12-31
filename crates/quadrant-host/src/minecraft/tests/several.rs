//! More than one connected account, and who plays.

use chrono::Duration;
use quadrant_core::account::minecraft::offline_name::OfflineName;
use uuid::Uuid;

use super::*;
use crate::testing::uuid;

impl Setup {
    /// Connects Notch and then jeb_.
    pub(super) async fn with_two() -> (Self, ConnectionId, ConnectionId) {
        let setup = Self::new();
        let notch = connect(setup.minecraft(), None).await.unwrap();
        setup.fake.cloud().player = Some(JEB);
        let jeb = connect(setup.minecraft(), None).await.unwrap();
        (setup, notch.id, jeb.id)
    }

    pub(super) fn names(&self) -> Vec<String> {
        let rows = self.fake.cloud().rows.clone();
        rows.into_iter().map(|row| row.profile.unwrap().1).collect()
    }
}

pub(super) fn as_player(player: (&str, &str)) -> PlayAs {
    PlayAs {
        account: Some(player.0.parse().unwrap()),
        offline: false,
    }
}

const OFFLINE: PlayAs = PlayAs {
    account: None,
    offline: true,
};

/// Who plays, and whether with a session.
pub(super) async fn plays(minecraft: &Minecraft, who: PlayAs) -> (String, bool) {
    match minecraft.player(who).await.unwrap() {
        Player::Online(session) => (session.profile.name, true),
        Player::Offline(profile) => (profile.name, false),
    }
}

#[tokio::test]
async fn each_account_has_a_session_of_its_own() {
    let (setup, notch, jeb) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    let status = minecraft.status().await.unwrap();
    let shown = status.accounts.iter().map(|account| &account.connection);
    let shown: Vec<_> = shown
        .map(|connection| (connection.id, connection.is_default))
        .collect();
    assert_eq!(shown, [(notch, true), (jeb, false)]);

    let (first, second) = tokio::join!(minecraft.session(notch), minecraft.session(jeb));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.profile.name, "Notch");
    assert_eq!(second.profile.name, "jeb_");
    assert_ne!(first.access_token, second.access_token);
    assert_eq!(setup.fake.cloud().renewals, 0, "both came with connecting");
}

#[tokio::test]
async fn the_default_plays_unless_another_is_chosen() {
    let (setup, notch, jeb) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    let default = PlayAs::default();
    assert_eq!(plays(minecraft, default).await.0, "Notch");
    assert_eq!(plays(minecraft, as_player(JEB)).await.0, "jeb_");

    minecraft.make_default(jeb).await.unwrap();
    assert_eq!(plays(minecraft, default).await.0, "jeb_");
    assert_eq!(plays(minecraft, as_player(NOTCH)).await.0, "Notch");

    // Another computer changed it back.
    let (_folders, other) = other_computer();
    other.minecraft().make_default(notch).await.unwrap();
    assert_eq!(plays(minecraft, default).await.0, "Notch");
}

#[tokio::test]
async fn nobody_plays_in_the_place_of_an_account_that_is_gone() {
    let (setup, _, jeb) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    minecraft.disconnect(jeb).await.unwrap();
    for offline in [false, true] {
        let who = PlayAs {
            offline,
            ..as_player(JEB)
        };
        let error = refused_as(minecraft.player(who).await);
        let expected = if offline {
            matches!(error, MinecraftError::NeverOnline)
        } else {
            matches!(error, MinecraftError::AccountGone)
        };
        assert!(expected, "{error:?}");
    }
    assert_eq!(plays(minecraft, PlayAs::default()).await.0, "Notch");
}

#[tokio::test]
async fn everybody_who_was_heard_of_is_hidden_from_others() {
    let (setup, notch, jeb) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    let known = |minecraft: &Minecraft| {
        let players = minecraft.known_players().into_iter();
        players
            .map(|(name, id)| (id.to_string(), name))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let both = [NOTCH, JEB].map(|(id, name)| (id.to_string(), name.to_string()));
    let both = std::collections::BTreeSet::from(both);
    assert_eq!(known(minecraft), both);
    // What they played stays on this computer.
    minecraft.disconnect(jeb).await.unwrap();
    assert_eq!(known(minecraft), both);

    // Nor do they have to have played here.
    let (_folders, other) = other_computer();
    assert!(known(other.minecraft()).is_empty());
    other.minecraft().status().await.unwrap();
    let left = known(other.minecraft());
    assert_eq!(left.len(), 1);
    assert!(left.is_subset(&both));

    minecraft.disconnect(notch).await.unwrap();
    minecraft.forget().unwrap();
    assert!(known(minecraft).is_empty());
}

#[tokio::test]
async fn another_account_under_the_same_connection_isnt_the_chosen_one() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    setup.minecraft().session(setup.id()).await.unwrap();
    // Another computer signs in to another account, and tells no name yet.
    setup.fake.cloud().player = Some(JEB);
    setup.fake.cloud().profile_down = true;
    setup
        .fake
        .cloud()
        .connect(Protection::Server, "refresh-x".to_string());
    let error = refused_as(setup.minecraft().player(as_player(NOTCH)).await);
    assert!(matches!(error, MinecraftError::AccountGone), "{error:?}");
}

#[tokio::test]
async fn connecting_an_account_twice_leaves_one_and_nothing_of_the_older() {
    let (setup, notch, jeb) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    setup.fake.cloud().player = Some(NOTCH);
    let again = connect(minecraft, Some(password("p"))).await.unwrap();
    assert_ne!(again.id, notch);
    assert!(again.is_default, "it takes the place of the older one");
    assert_eq!(setup.names(), ["Notch", "jeb_"]);

    let secrets = setup.fixture.folders.secrets();
    let is_kept = |id: ConnectionId| {
        use quadrant_core::ports::SecretStore as _;
        let entry = format!("minecraftPlayer-{id}");
        secrets.get_secret(&entry).unwrap().is_some()
    };
    assert!(is_kept(again.id) && is_kept(jeb));
    assert!(!is_kept(notch));
    // Its id is as good as the new one.
    let session = minecraft.session(notch).await.unwrap();
    assert_eq!(session.profile.name, "Notch");
}

#[tokio::test]
async fn each_password_opens_its_own_account() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let notch = connect(minecraft, Some(password("n"))).await.unwrap().id;
    setup.fake.cloud().player = Some(JEB);
    let jeb = connect(minecraft, Some(password("j"))).await.unwrap().id;

    let (_folders, other) = other_computer();
    let theirs = other.minecraft();
    let wrong = theirs.unlock(jeb, password("n")).await;
    assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
    let session = theirs.unlock(jeb, password("j")).await.unwrap();
    assert_eq!(session.profile.name, "jeb_");
    let status = theirs.status().await.unwrap();
    let needed = status
        .accounts
        .iter()
        .map(|account| account.password_needed);
    assert_eq!(needed.collect::<Vec<_>>(), [true, false]);

    let Err(locked) = theirs.player(PlayAs::default()).await else {
        panic!("it takes the password");
    };
    assert!(matches!(locked.error, MinecraftError::PasswordRequired));
    assert_eq!(locked.connection, Some(notch));
    assert_eq!(locked.name.as_deref(), Some("Notch"));
}

#[tokio::test]
async fn there_is_a_limit_to_accounts() {
    let setup = Setup::new();
    let players = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    for name in players {
        let id: &'static str = Uuid::new_v4().to_string().leak();
        setup.fake.cloud().connect_another((id, name));
    }
    let refused = connect(setup.minecraft(), None).await;
    assert!(matches!(
        refused,
        Err(ConnectError::Minecraft(MinecraftError::TooManyAccounts))
    ));
}

#[tokio::test]
async fn playing_offline_on_purpose_takes_one_online_start_and_asks_nobody() {
    let (setup, ..) = Setup::with_two().await;
    let (folders, other) = other_computer();
    let error = refused_as(other.minecraft().player(OFFLINE).await);
    assert!(matches!(error, MinecraftError::NeverOnline));
    assert!(other.minecraft().offline_players().is_empty());

    assert_eq!(
        plays(other.minecraft(), PlayAs::default()).await,
        ("Notch".to_string(), true)
    );
    let asked = setup.fake.cloud().received.len();
    let restarted = folders.host();
    let minecraft = restarted.minecraft();
    let expected = ("Notch".to_string(), false);
    assert_eq!(plays(minecraft, OFFLINE).await, expected);
    assert_eq!(setup.fake.cloud().received.len(), asked);

    // The other account wasn't used here.
    let jeb = PlayAs {
        offline: true,
        ..as_player(JEB)
    };
    let error = refused_as(minecraft.player(jeb).await);
    assert!(matches!(error, MinecraftError::NeverOnline));
    let players = minecraft.offline_players();
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].uuid, uuid(NOTCH));
}

#[tokio::test]
async fn an_old_proof_is_renewed_where_there_is_a_network() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let folders = &setup.fixture.folders;
    // Each time as after a restart, without the session in memory.
    let play = async || folders.host().minecraft().player(OFFLINE).await;
    let is_offline = |player: &Result<Player, NoPlayer>| matches!(player, Ok(Player::Offline(_)));

    folders
        .host()
        .minecraft()
        .kept
        .age_players(Duration::days(29));
    assert!(is_offline(&play().await));
    assert_eq!(setup.fake.cloud().renewals, 0);

    folders
        .host()
        .minecraft()
        .kept
        .age_players(Duration::days(2));
    setup.fake.cloud().api_down = true;
    assert!(is_offline(&play().await), "without a network it goes on");
    setup.fake.cloud().api_down = false;
    assert!(is_offline(&play().await));
    assert_eq!(setup.fake.cloud().renewals, 1);
    assert!(is_offline(&play().await));
    assert_eq!(setup.fake.cloud().renewals, 1, "the proof is new");

    // A clock that was ahead makes no proof that lasts for years.
    folders
        .host()
        .minecraft()
        .kept
        .age_players(Duration::days(-400));
    setup.fake.cloud().revoked = true;
    let error = refused_as(play().await);
    assert!(matches!(error, MinecraftError::ReconnectNeeded));
    setup.fake.cloud().api_down = true;
    let error = refused_as(play().await);
    assert!(matches!(error, MinecraftError::NeverOnline));
}

#[tokio::test]
async fn a_refusal_without_a_name_isnt_a_missing_network() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let folders = &setup.fixture.folders;
    let old = folders.host();
    old.minecraft().kept.age_players(Duration::days(31));
    setup.fake.cloud().xbox_error = Some(1);
    for who in [OFFLINE, PlayAs::default()] {
        let error = refused_as(folders.host().minecraft().player(who).await);
        assert!(matches!(error, MinecraftError::Refused(_)), "{error:?}");
    }
    setup.fake.cloud().xbox_error = None;
    assert!(folders.host().minecraft().player(OFFLINE).await.is_ok());
}

#[tokio::test]
async fn without_a_network_the_last_default_plays() {
    let (setup, _, jeb) = Setup::with_two().await;
    let folders = &setup.fixture.folders;
    let last = |host: &QuadrantHost| host.minecraft().offline_players()[0].name.clone();
    assert_eq!(last(&setup.fixture.host), "Notch");
    setup.minecraft().make_default(jeb).await.unwrap();
    setup.fake.cloud().api_down = true;
    let host = folders.host();
    assert_eq!(last(&host), "jeb_");
    let expected = |name: &str| (name.to_string(), false);
    let minecraft = host.minecraft();
    assert_eq!(plays(minecraft, PlayAs::default()).await, expected("jeb_"));
    assert_eq!(plays(minecraft, as_player(NOTCH)).await, expected("Notch"));
}

fn made_up(name: &str) -> (OfflineName, PlayAs) {
    let name = OfflineName::new(name).unwrap();
    let who = PlayAs {
        account: Some(name.uuid()),
        offline: false,
    };
    (name, who)
}

#[tokio::test]
async fn a_made_up_name_plays_offline_for_who_owns_the_game() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let (name, who) = made_up("Herobrine");
    let nobody = minecraft.add_offline_name(name.clone()).await;
    assert!(matches!(nobody, Err(MinecraftError::NotConnected)));
    connect(minecraft, None).await.unwrap();

    // Having it connected is enough, on a computer it never played on too.
    let (folders, other) = other_computer();
    setup.fake.cloud().has_no_profiles = true;
    let unowned = other.minecraft().add_offline_name(name.clone()).await;
    assert!(matches!(unowned, Err(MinecraftError::NoMinecraft)));
    setup.fake.cloud().has_no_profiles = false;
    other.minecraft().add_offline_name(name).await.unwrap();

    setup.fake.cloud().api_down = true;
    let host = folders.host();
    let expected = ("Herobrine".to_string(), false);
    assert_eq!(plays(host.minecraft(), who).await, expected);
    let default = plays(host.minecraft(), PlayAs::default()).await;
    assert_eq!(default.0, "Notch", "it takes nobody's place");
    setup.fake.cloud().api_down = false;

    host.minecraft().disconnect(setup.id()).await.unwrap();
    let error = refused_as(host.minecraft().player(who).await);
    assert!(matches!(error, MinecraftError::NotConnected), "{error:?}");
}

#[tokio::test]
async fn a_made_up_name_needs_a_new_proof_after_a_while() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let (name, who) = made_up("Herobrine");
    setup.minecraft().add_offline_name(name).await.unwrap();
    let folders = &setup.fixture.folders;
    let old = folders.host();
    old.minecraft().kept.age_players(Duration::days(31));

    setup.fake.cloud().api_down = true;
    assert!(folders.host().minecraft().player(who).await.is_ok());
    setup.fake.cloud().api_down = false;
    setup.fake.cloud().microsoft_down = true;
    assert!(folders.host().minecraft().player(who).await.is_ok());
    setup.fake.cloud().microsoft_down = false;
    setup.fake.cloud().revoked = true;
    let error = refused_as(folders.host().minecraft().player(who).await);
    assert!(
        matches!(error, MinecraftError::ReconnectNeeded),
        "{error:?}"
    );
}

#[tokio::test]
async fn made_up_names_are_told_apart_and_end_with_the_sign_in() {
    let (setup, ..) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    let (name, who) = made_up("Herobrine");
    minecraft.add_offline_name(name.clone()).await.unwrap();
    for taken in ["herobrine", "NOTCH", "Jeb_"] {
        let added = minecraft.add_offline_name(made_up(taken).0).await;
        assert!(matches!(added, Err(MinecraftError::NameTaken)), "{taken}");
    }
    let is_hidden = || {
        let mut known = minecraft.known_players().into_iter();
        known.any(|(name, _)| name == "Herobrine")
    };
    assert!(is_hidden());
    minecraft.remove_offline_name(name.uuid()).unwrap();
    assert!(minecraft.offline_names().unwrap().is_empty());
    assert!(is_hidden(), "older logs still have it");
    for offline in [false, true] {
        let error = refused_as(minecraft.player(PlayAs { offline, ..who }).await);
        assert!(matches!(error, MinecraftError::NameGone), "{error:?}");
    }

    minecraft.add_offline_name(name).await.unwrap();
    // Another sign-in, by a build that knows nothing of the names.
    let folders = &setup.fixture.folders;
    folders.set(&crate::keyring::LAST_LOGIN, Some("next".to_string()));
    assert!(minecraft.offline_names().unwrap().is_empty());
    minecraft.forget().unwrap();
    assert!(!is_hidden());
}

#[tokio::test]
async fn a_name_of_an_account_that_never_played_here_is_taken() {
    let (_setup, notch, _) = Setup::with_two().await;
    let (folders, other) = other_computer();
    other.minecraft().session(notch).await.unwrap();
    // As in another process, which has heard of nobody yet.
    let host = folders.host();
    let added = host.minecraft().add_offline_name(made_up("jeb_").0).await;
    assert!(matches!(added, Err(MinecraftError::NameTaken)), "{added:?}");
}

#[tokio::test]
async fn the_account_that_only_needs_its_password_is_asked_for() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    setup.fake.cloud().player = Some(JEB);
    let jeb = connect(setup.minecraft(), Some(password("p"))).await;
    let jeb = jeb.unwrap().id;
    let (_folders, other) = other_computer();
    setup.fake.cloud().revoked = true;
    let nobody = other.minecraft().prove_ownership().await.unwrap_err();
    assert!(matches!(nobody.error, MinecraftError::PasswordRequired));
    assert_eq!(nobody.connection, Some(jeb));

    setup.fake.cloud().revoked = false;
    other.minecraft().unlock(jeb, password("p")).await.unwrap();
    let (name, who) = made_up("Herobrine");
    other.minecraft().add_offline_name(name).await.unwrap();
    assert!(other.minecraft().player(who).await.is_ok());
}
