mod several;
mod wardrobe;

use quadrant_core::error::is_signed_out;
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
};

use super::{connect::*, *};
use crate::{
    QuadrantHost,
    loopback::{AnswerPages, Loopback, Name, NoAnswer},
    testing::{FakeMinecraft, Fixture, Folders, JEB, NOTCH},
};

/// A signed-in computer and the services around it.
struct Setup {
    // Goes first, while the fixture still keeps other tests waiting.
    fake: FakeMinecraft,
    fixture: Fixture,
}

impl Setup {
    fn new() -> Self {
        let fixture = Fixture::new();
        let fake = FakeMinecraft::on(&fixture.server);
        Self { fake, fixture }
    }

    fn minecraft(&self) -> &Minecraft {
        self.fixture.host.minecraft()
    }

    /// Of the default connection.
    fn id(&self) -> ConnectionId {
        self.fake.row().id
    }

    /// Makes Minecraft give out sessions that are over at once, so each
    /// caller needs a new one.
    fn end_sessions_at_once(&self) {
        self.fake.cloud().session_secs = 0;
    }
}

/// Another computer with the same Quadrant ID.
fn other_computer() -> (Folders, QuadrantHost) {
    let folders = Folders::new();
    folders.sign_in();
    let host = folders.host();
    (folders, host)
}

fn password(text: &str) -> Password {
    Password::new(text.to_string()).unwrap()
}

/// Connects with a browser that comes back with `answer`.
async fn connect_with(
    minecraft: &Minecraft,
    again: Option<ConnectionId>,
    password: Option<Password>,
    answer: &str,
) -> Result<Connected, ConnectError> {
    let listener = Loopback::on(0, Name::Localhost).await.unwrap();
    let port = listener.port();
    let (opened, open) = tokio::sync::oneshot::channel();
    let browser = async {
        if open.await.is_err() {
            return;
        }
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!("GET /?{answer}&state=connect-state HTTP/1.1\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.read_to_string(&mut String::new()).await.unwrap();
    };
    let pages = AnswerPages {
        signed_in: String::new(),
        denied: String::new(),
        foreign: String::new(),
    };
    let connecting = minecraft.connect_on(
        listener,
        again,
        password.map(|password| Lock {
            password,
            ask_every_time: false,
        }),
        |url| {
            assert_eq!(url.host_str(), Some("login.microsoftonline.com"));
            opened.send(()).unwrap();
        },
        std::future::pending(),
        pages,
    );
    tokio::join!(connecting, browser).0
}

async fn connect(
    minecraft: &Minecraft,
    password: Option<Password>,
) -> Result<Connection, ConnectError> {
    let connected = connect_with(minecraft, None, password, "code=code").await;
    connected.map(|connected| connected.connection)
}

async fn reconnect(
    minecraft: &Minecraft,
    id: ConnectionId,
    password: Option<Password>,
) -> Result<Connection, ConnectError> {
    let connected = connect_with(minecraft, Some(id), password, "code=code").await;
    connected.map(|connected| connected.connection)
}

fn code(error: &MinecraftError) -> Option<ErrorCode> {
    match error {
        MinecraftError::Failed(error) => error.downcast_ref().copied(),
        _ => None,
    }
}

#[tokio::test]
async fn connecting_gives_a_session_that_is_used_until_it_ends() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    assert!(minecraft.status().await.unwrap().accounts.is_empty());

    let connection = connect(minecraft, None).await.unwrap();

    assert_eq!(connection.protection, Protection::Server);
    assert_eq!(connection.name.as_deref(), Some("Notch"));
    let session = minecraft.session(setup.id()).await.unwrap();
    assert_eq!(session.profile.name, "Notch");
    assert_eq!(setup.fake.cloud().renewals, 0);

    // A computer that didn't connect it needs nothing but the Quadrant ID.
    let (_folders, other) = other_computer();
    assert!(!other.minecraft().status().await.unwrap().accounts[0].password_needed);
    other.minecraft().session(setup.id()).await.unwrap();
    other.minecraft().session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.cloud().renewals, 1);
}

#[tokio::test]
async fn callers_at_once_share_one_renewal() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let (_folders, other) = other_computer();
    let minecraft = other.minecraft();
    let (first, second, third) = tokio::join!(
        minecraft.session(setup.id()),
        minecraft.session(setup.id()),
        minecraft.session(setup.id())
    );
    let token = first.unwrap().access_token;
    assert_eq!(second.unwrap().access_token, token);
    assert_eq!(third.unwrap().access_token, token);
    assert_eq!(setup.fake.cloud().renewals, 1);
}

#[tokio::test]
async fn a_refusal_in_the_browser_changes_nothing() {
    let setup = Setup::new();
    let refused = connect_with(setup.minecraft(), None, None, "error=access_denied").await;
    assert!(
        matches!(&refused, Err(ConnectError::NoAnswer(NoAnswer::Denied(reason)))
            if reason == "access_denied"),
        "{refused:?}"
    );
    assert!(setup.fake.cloud().rows.is_empty());
}

#[tokio::test]
async fn an_account_without_minecraft_doesnt_stay_connected() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    setup.fake.cloud().player = None;
    let refused = |outcome: &Result<Connection, ConnectError>| {
        matches!(
            outcome,
            Err(ConnectError::Minecraft(MinecraftError::NoMinecraft))
        )
    };
    assert!(refused(&connect(minecraft, None).await));
    assert!(setup.fake.cloud().rows.is_empty());

    // With a password nothing was stored yet, so the last one stays.
    setup.fake.cloud().player = Some(NOTCH);
    connect(minecraft, None).await.unwrap();
    setup.fake.cloud().player = None;
    assert!(refused(&connect(minecraft, Some(password("p"))).await));
    assert_eq!(setup.fake.row().protection, Protection::Server);
}

#[tokio::test]
async fn an_account_without_minecraft_never_costs_the_next_sign_in_its_connection() {
    let setup = Setup::new();
    setup.fake.cloud().player = None;
    let config = setup.fixture.folders.config.clone();
    setup.fake.cloud().before_profile = Some(Box::new(move |_| {
        use quadrant_core::ports::SettingsStore as _;
        config
            .set(&crate::keyring::LAST_LOGIN, Some("another".to_string()))
            .unwrap();
    }));
    let Err(ConnectError::Minecraft(error)) = connect(setup.minecraft(), None).await else {
        panic!("the sign-in it began with is over");
    };
    assert!(is_signed_out(&error.into()));
    assert!(setup.fake.cloud().rows.len() == 1);
}

#[tokio::test]
async fn an_account_xbox_wants_something_of_stays_connected() {
    for lock in [None, Some(password("p"))] {
        let setup = Setup::new();
        let protection = match lock {
            Some(_) => Protection::Password,
            None => Protection::Server,
        };
        setup.fake.cloud().xbox_error = Some(2_148_916_233);
        let outcome = connect(setup.minecraft(), lock).await;
        assert!(
            matches!(
                outcome,
                Err(ConnectError::Minecraft(MinecraftError::NoXboxAccount))
            ),
            "{outcome:?}"
        );
        setup.fake.cloud().xbox_error = None;
        setup.minecraft().session(setup.id()).await.unwrap();
        assert_eq!(setup.fake.row().protection, protection);
    }
}

#[tokio::test]
async fn a_known_account_isnt_replaced_by_one_that_nobody_could_look_at() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let notch = connect(minecraft, None).await.unwrap();
    // Another Microsoft account, or Xbox can't say whose.
    setup.fake.cloud().player = Some(JEB);
    setup.fake.cloud().xbox_error = Some(2_148_916_233);
    let refused = reconnect(minecraft, notch.id, Some(password("p"))).await;
    assert!(
        matches!(
            refused,
            Err(ConnectError::Minecraft(MinecraftError::NoXboxAccount))
        ),
        "{refused:?}"
    );
    assert_eq!(setup.fake.row().revision, notch.revision);
    setup.fake.cloud().xbox_error = None;
    let session = minecraft.session(notch.id).await.unwrap();
    assert_eq!(session.profile.name, "Notch");
}

#[tokio::test]
async fn a_password_is_asked_for_once_per_computer() {
    let setup = Setup::new();
    connect(setup.minecraft(), Some(password("correct horse")))
        .await
        .unwrap();
    setup.end_sessions_at_once();
    let connected = setup.fake.row().revision;

    // Started again, this computer still has the key.
    let restarted = setup.fixture.folders.host();
    assert!(!restarted.minecraft().status().await.unwrap().accounts[0].password_needed);
    restarted.minecraft().session(setup.id()).await.unwrap();

    let (folders, other) = other_computer();
    let minecraft = other.minecraft();
    assert!(minecraft.status().await.unwrap().accounts[0].password_needed);
    let locked = minecraft.session(setup.id()).await;
    assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
    let wrong = minecraft.unlock(setup.id(), password("wrong horse")).await;
    assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
    assert!(minecraft.status().await.unwrap().accounts[0].password_needed);
    minecraft
        .unlock(setup.id(), password("correct horse"))
        .await
        .unwrap();
    let restarted = folders.host();
    restarted.minecraft().session(setup.id()).await.unwrap();

    // Each renewal was stored for the next computer.
    assert_eq!(setup.fake.cloud().renewals, 3);
    assert_eq!(setup.fake.row().revision, connected + 3);
    setup.minecraft().session(setup.id()).await.unwrap();
    let received = setup.fake.cloud().received.clone();
    assert!(!received.contains("horse"), "the API saw a password");
}

#[tokio::test]
async fn a_renewal_never_overwrites_what_another_computer_stored() {
    let setup = Setup::new();
    connect(setup.minecraft(), Some(password("p")))
        .await
        .unwrap();
    setup.end_sessions_at_once();
    let restarted = setup.fixture.folders.host();

    let connected = setup.fake.row().revision;
    setup.fake.cloud().meddle = Some(Box::new(|_| {}));
    restarted.minecraft().session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.row().revision, connected + 1);
    // It has the same password, so the key here still fits.
    restarted.minecraft().session(setup.id()).await.unwrap();

    let owner = Owner::new("user-1", setup.id());
    let (theirs, _) = Envelope::seal(
        &Secret::new("refresh-x".into()),
        &password("theirs"),
        &owner,
    )
    .unwrap();
    let theirs = theirs.to_json();
    let stored = theirs.clone();
    setup.fake.cloud().meddle = Some(Box::new(|row| {
        row.stored = stored;
    }));
    restarted.minecraft().session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.row().stored, theirs);
    assert!(restarted.minecraft().status().await.unwrap().accounts[0].password_needed);
    restarted
        .minecraft()
        .unlock(setup.id(), password("theirs"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_changed_password_is_asked_for_on_every_other_computer() {
    let setup = Setup::new();
    connect(setup.minecraft(), Some(password("old")))
        .await
        .unwrap();
    setup.end_sessions_at_once();
    let (_folders, other) = other_computer();
    other
        .minecraft()
        .unlock(setup.id(), password("old"))
        .await
        .unwrap();

    let minecraft = setup.minecraft();
    let wrong = minecraft
        .change_password(setup.id(), password("other"), password("new"))
        .await;
    assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
    // Another computer renews the sign-in right before it is stored.
    setup.fake.cloud().meddle = Some(Box::new(|_| {}));
    minecraft
        .change_password(setup.id(), password("old"), password("new"))
        .await
        .unwrap();

    minecraft.session(setup.id()).await.unwrap();
    let theirs = other.minecraft();
    let locked = theirs.session(setup.id()).await;
    assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
    assert!(theirs.status().await.unwrap().accounts[0].password_needed);
    let old = theirs.unlock(setup.id(), password("old")).await;
    assert!(matches!(old, Err(MinecraftError::WrongPassword)));
    theirs.unlock(setup.id(), password("new")).await.unwrap();
}

#[tokio::test]
async fn without_its_password_a_connection_needs_none_anywhere() {
    let setup = Setup::new();
    connect(setup.minecraft(), Some(password("p")))
        .await
        .unwrap();
    setup.end_sessions_at_once();
    let (_folders, other) = other_computer();
    other
        .minecraft()
        .unlock(setup.id(), password("p"))
        .await
        .unwrap();

    let minecraft = setup.minecraft();
    let wrong = minecraft.remove_password(setup.id(), password("q")).await;
    assert!(matches!(wrong, Err(MinecraftError::WrongPassword)));
    let connection = minecraft
        .remove_password(setup.id(), password("p"))
        .await
        .unwrap();
    assert_eq!(connection.protection, Protection::Server);

    minecraft.session(setup.id()).await.unwrap();
    // This one still has a key, for an envelope that is gone.
    other.minecraft().session(setup.id()).await.unwrap();
    let again = minecraft.remove_password(setup.id(), password("p")).await;
    assert!(matches!(again, Err(MinecraftError::Changed)));
}

#[tokio::test]
async fn a_password_turned_off_during_a_renewal_doesnt_fail_it() {
    for has_key in [true, false] {
        let setup = Setup::new();
        connect(setup.minecraft(), Some(password("p")))
            .await
            .unwrap();
        setup.end_sessions_at_once();
        let (_folders, other) = other_computer();
        let minecraft = other.minecraft();
        if has_key {
            minecraft.unlock(setup.id(), password("p")).await.unwrap();
        }
        setup.fake.cloud().before_renewal = Some(Box::new(|row| {
            row.protection = Protection::Server;
            row.stored = "refresh-x".to_string();
        }));
        if has_key {
            minecraft.session(setup.id()).await.unwrap();
        } else {
            minecraft.unlock(setup.id(), password("p")).await.unwrap();
        }
        assert_eq!(setup.fake.row().protection, Protection::Server);
        assert!(!minecraft.status().await.unwrap().accounts[0].password_needed);
    }
}

#[tokio::test]
async fn ask_every_time_keeps_no_key() {
    let setup = Setup::new();
    connect(setup.minecraft(), Some(password("p")))
        .await
        .unwrap();
    let secrets = setup.fixture.folders.secrets();
    let entry = format!("minecraftDataKey-{}", setup.id());
    let has_key = || {
        use quadrant_core::ports::SecretStore as _;
        secrets.get_secret(&entry).unwrap().is_some()
    };
    assert!(has_key());
    setup.minecraft().ask_every_time(true).unwrap();
    assert!(!has_key());

    let restarted = setup.fixture.folders.host();
    let minecraft = restarted.minecraft();
    assert!(minecraft.asks_every_time().unwrap());
    assert!(minecraft.status().await.unwrap().accounts[0].password_needed);
    minecraft.unlock(setup.id(), password("p")).await.unwrap();
    assert!(!has_key());
    // The session it gave lasts, though.
    minecraft.session(setup.id()).await.unwrap();
    assert!(!minecraft.status().await.unwrap().accounts[0].password_needed);

    minecraft.ask_every_time(false).unwrap();
    minecraft.unlock(setup.id(), password("p")).await.unwrap();
    assert!(has_key());
}

#[tokio::test]
async fn the_next_sign_in_finds_neither_the_session_nor_the_key() {
    for signs_out_first in [true, false] {
        let setup = Setup::new();
        let host = &setup.fixture.host;
        setup.fixture.accept_sign_in("second-access");
        connect(setup.minecraft(), Some(password("p")))
            .await
            .unwrap();
        if signs_out_first {
            host.clear_account_token().await.unwrap();
            let error = host.minecraft().session(setup.id()).await.unwrap_err();
            assert!(is_signed_out(&error.into()));
        }
        host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
        assert!(host.minecraft().status().await.unwrap().accounts[0].password_needed);
        let locked = host.minecraft().session(setup.id()).await;
        assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
    }
}

#[tokio::test]
async fn another_process_that_signs_in_ends_the_session_here() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    setup.fixture.accept_sign_in("second-access");
    let other_process = setup.fixture.folders.host();
    other_process
        .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
        .await
        .unwrap();
    setup.minecraft().session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.cloud().renewals, 1);
}

#[tokio::test]
async fn a_name_is_never_given_to_what_was_connected_meanwhile() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    setup.end_sessions_at_once();
    connect(minecraft, None).await.unwrap();
    setup.fake.cloud().player = Some(JEB);
    setup.fake.cloud().before_profile = Some(Box::new(|cloud| {
        cloud.connect(Protection::Server, "refresh-x".to_string());
    }));
    minecraft.session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.row().profile, None);
    // The next session reports whose it is.
    minecraft.session(setup.id()).await.unwrap();
    assert_eq!(setup.fake.row().profile.unwrap().1, "jeb_");
}

#[tokio::test]
async fn a_check_asks_microsoft_even_while_a_session_is_good() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    setup.fake.cloud().profile_down = true;
    let connection = connect(minecraft, None).await.unwrap();
    assert_eq!(connection.name, None);
    assert!(
        minecraft.check(setup.id()).await.is_err(),
        "the name isn't stored"
    );
    setup.fake.cloud().profile_down = false;
    minecraft.check(setup.id()).await.unwrap();
    assert_eq!(setup.fake.row().profile.unwrap().1, "Notch");

    setup.fake.cloud().revoked = true;
    minecraft.session(setup.id()).await.unwrap();
    let ended = minecraft.check(setup.id()).await;
    assert!(matches!(ended, Err(MinecraftError::ReconnectNeeded)));
    assert!(setup.fake.row().needs_reconnect);
}

#[tokio::test]
async fn a_check_that_takes_the_password_says_so() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    connect(minecraft, Some(password("p"))).await.unwrap();
    minecraft.ask_every_time(true).unwrap();
    assert!(!minecraft.status().await.unwrap().accounts[0].password_needed);
    let locked = minecraft.check(setup.id()).await;
    assert!(matches!(locked, Err(MinecraftError::PasswordRequired)));
    assert!(minecraft.status().await.unwrap().accounts[0].password_needed);
    minecraft.unlock(setup.id(), password("p")).await.unwrap();
}

#[tokio::test]
async fn a_replaced_account_isnt_used_before_its_name_is_known() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    connect(minecraft, None).await.unwrap();
    setup.fake.cloud().player = Some(JEB);
    setup
        .fake
        .cloud()
        .connect(Protection::Server, "refresh-x".to_string());
    let status = minecraft.status().await.unwrap();
    assert_eq!(status.accounts[0].connection.name, None);
    assert_eq!(
        minecraft.session(setup.id()).await.unwrap().profile.name,
        "jeb_"
    );
}

#[tokio::test]
async fn the_status_tells_that_another_computer_changed_the_password() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    connect(minecraft, Some(password("old"))).await.unwrap();
    let (folders, other) = other_computer();
    other
        .minecraft()
        .unlock(setup.id(), password("old"))
        .await
        .unwrap();
    minecraft
        .change_password(setup.id(), password("old"), password("new"))
        .await
        .unwrap();
    // What it has lasts, but the next one takes the new password.
    assert!(!other.minecraft().status().await.unwrap().accounts[0].password_needed);
    let restarted = folders.host();
    let theirs = restarted.minecraft();
    assert!(theirs.status().await.unwrap().accounts[0].password_needed);
    theirs.unlock(setup.id(), password("new")).await.unwrap();
    assert!(!theirs.status().await.unwrap().accounts[0].password_needed);
    let restarted = folders.host();
    assert!(!restarted.minecraft().status().await.unwrap().accounts[0].password_needed);
}

#[tokio::test]
async fn a_sign_in_microsoft_ended_is_told_until_it_is_connected_again() {
    for lock in [None, Some("p")] {
        let lock = || lock.map(password);
        let setup = Setup::new();
        let minecraft = setup.minecraft();
        setup.end_sessions_at_once();
        connect(minecraft, lock()).await.unwrap();

        setup.fake.cloud().microsoft_down = true;
        let failed = minecraft.session(setup.id()).await;
        assert!(matches!(failed, Err(MinecraftError::Failed(_))));
        setup.fake.cloud().microsoft_down = false;
        setup.fake.cloud().revoked = true;
        let ended = minecraft.session(setup.id()).await;
        assert!(matches!(ended, Err(MinecraftError::ReconnectNeeded)));
        // The server can't know it of a sign-in with a password.
        let status = minecraft.status().await.unwrap();
        let connection = &status.accounts[0].connection;
        assert_eq!(connection.needs_reconnect, lock().is_none());

        setup.fake.cloud().revoked = false;
        let connection = reconnect(minecraft, setup.id(), lock()).await.unwrap();
        assert_eq!(connection.id, setup.id());
        assert!(!connection.needs_reconnect);
        minecraft.session(setup.id()).await.unwrap();
    }
}

#[tokio::test]
async fn a_server_with_the_feature_off_shows_and_removes_what_is_connected() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    connect(minecraft, Some(password("p"))).await.unwrap();
    setup.fake.cloud().enabled = false;
    let restarted = setup.fixture.folders.host();
    let status = restarted.minecraft().status().await.unwrap();
    assert!(!status.enabled && status.accounts.len() == 1);
    restarted.minecraft().disconnect(setup.id()).await.unwrap();
    assert!(setup.fake.cloud().rows.is_empty());
}

#[tokio::test]
async fn an_old_sign_in_is_renewed_only_where_that_helps() {
    let setup = Setup::new();
    setup.fake.cloud().lacks_scope = true;
    let old = setup.minecraft().status().await;
    assert!(matches!(old, Err(MinecraftError::SignInAgain)));
    setup.fake.cloud().enabled = false;
    let status = setup.minecraft().status().await.unwrap();
    assert!(!status.enabled && status.accounts.is_empty());
}

fn refused_as(player: Result<Player, NoPlayer>) -> MinecraftError {
    match player {
        Ok(player) => panic!("{player:?} plays"),
        Err(nobody) => nobody.error,
    }
}

/// The name to play offline with.
async fn offline(host: &QuadrantHost) -> Option<String> {
    match host.minecraft().player(PlayAs::default()).await {
        Ok(Player::Offline(player)) => Some(player.name),
        Ok(Player::Online(_)) => panic!("there was a session"),
        Err(_) => None,
    }
}

#[tokio::test]
async fn only_a_verified_player_plays_offline() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let (folders, other) = other_computer();
    setup.fake.cloud().microsoft_down = true;
    assert_eq!(offline(&other).await, None, "never seen here");

    setup.fake.cloud().microsoft_down = false;
    let player = other.minecraft().player(PlayAs::default()).await.unwrap();
    assert!(matches!(player, Player::Online(session) if session.profile.name == "Notch"));

    // As after a restart, without the session in memory.
    setup.fake.cloud().microsoft_down = true;
    assert_eq!(offline(&folders.host()).await.as_deref(), Some("Notch"));

    // Another sign-in, by a build that knows nothing of the player here.
    folders.set(&crate::keyring::LAST_LOGIN, Some("next".to_string()));
    assert_eq!(offline(&folders.host()).await, None);
}

#[tokio::test]
async fn a_refusal_or_the_end_of_the_connection_ends_offline_play() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let known = async || {
        let (folders, host) = other_computer();
        host.minecraft().session(setup.id()).await.unwrap();
        (folders, host)
    };
    let (signed_out, host) = known().await;
    host.clear_account_token().await.unwrap();
    signed_out.sign_in();
    let (refused, _) = known().await;
    let (told, _) = known().await;

    setup.fake.cloud().revoked = true;
    let refusal = refused.host().minecraft().player(PlayAs::default()).await;
    assert!(matches!(
        refused_as(refusal),
        MinecraftError::ReconnectNeeded
    ));
    setup.fake.cloud().revoked = false;
    setup.minecraft().disconnect(setup.id()).await.unwrap();
    told.host().minecraft().status().await.unwrap();

    // Something else is connected by now, and nothing answers.
    setup
        .fake
        .cloud()
        .connect(Protection::Server, "refresh".to_string());
    setup.fake.cloud().microsoft_down = true;
    for folders in [&signed_out, &refused, &told] {
        assert_eq!(offline(&folders.host()).await, None);
    }
    assert_eq!(
        offline(&setup.fixture.host).await,
        None,
        "disconnected here"
    );
}

#[tokio::test]
async fn a_refusal_ends_offline_play_wherever_it_is_found() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let id = connect(minecraft, Some(password("p"))).await.unwrap().id;
    let can_play = || !minecraft.offline_players().is_empty();

    setup.fake.cloud().revoked = true;
    assert!(can_play());
    let checked = minecraft.check(id).await;
    assert!(matches!(checked, Err(MinecraftError::ReconnectNeeded)));
    assert!(!can_play());

    setup.fake.cloud().revoked = false;
    minecraft.unlock(id, password("p")).await.unwrap();
    assert!(can_play());
    setup.fake.cloud().revoked = true;
    let unlocked = minecraft.unlock(id, password("p")).await;
    assert!(matches!(unlocked, Err(MinecraftError::ReconnectNeeded)));
    assert!(!can_play());

    // Minecraft's own word, while the session is good.
    setup.fake.cloud().revoked = false;
    minecraft.unlock(id, password("p")).await.unwrap();
    setup.fake.cloud().has_no_profiles = true;
    let looked = minecraft.wardrobe(id).await;
    assert!(matches!(looked, Err(MinecraftError::NoMinecraft)));
    assert!(!can_play());
}

#[tokio::test]
async fn a_refusal_that_another_computer_got_ends_offline_play_too() {
    let setup = Setup::new();
    connect(setup.minecraft(), None).await.unwrap();
    let (_folders, other) = other_computer();
    setup.fake.cloud().revoked = true;
    let ended = other.minecraft().session(setup.id()).await;
    assert!(matches!(ended, Err(MinecraftError::ReconnectNeeded)));

    assert!(!setup.minecraft().offline_players().is_empty());
    setup.minecraft().status().await.unwrap();
    assert!(setup.minecraft().offline_players().is_empty());
}

#[tokio::test]
async fn disconnecting_ends_it_on_every_computer() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    connect(minecraft, Some(password("p"))).await.unwrap();
    let (_folders, other) = other_computer();
    other
        .minecraft()
        .unlock(setup.id(), password("p"))
        .await
        .unwrap();

    let id = setup.id();
    other.minecraft().disconnect(id).await.unwrap();

    assert!(minecraft.status().await.unwrap().accounts.is_empty());
    for minecraft in [minecraft, other.minecraft()] {
        let gone = minecraft.session(id).await;
        assert!(matches!(gone, Err(MinecraftError::NotConnected)));
    }
    let again = minecraft.disconnect(id).await;
    assert!(matches!(again, Err(MinecraftError::NotConnected)));
}
