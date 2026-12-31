//! Connecting an account again: the old sign-in stays until the new one is seen
//! to be the same player's.

use uuid::Uuid;

use super::{
    several::{as_player, plays},
    *,
};

impl Setup {
    /// What the API has: each connection's id and sign-in, and whose it is.
    fn stored(&self) -> Vec<(ConnectionId, String, Option<String>)> {
        let rows = self.fake.cloud().rows.clone().into_iter();
        rows.map(|row| (row.id, row.stored, row.profile.map(|(_, name)| name)))
            .collect()
    }

    /// The only connection without a name.
    fn nameless(&self) -> ConnectionId {
        let rows = self.fake.cloud().rows.clone();
        let mut nameless = rows.into_iter().filter(|row| row.profile.is_none());
        let row = nameless.next().expect("each has a name");
        assert!(nameless.next().is_none());
        row.id
    }
}

/// Whether anything of the connection is in the keyring.
fn is_kept(setup: &Setup, id: ConnectionId) -> bool {
    use quadrant_core::ports::SecretStore as _;
    let secrets = setup.fixture.folders.secrets();
    ["Player", "DataKey"].iter().any(|what| {
        let entry = format!("minecraft{what}-{id}");
        secrets.get_secret(&entry).unwrap().is_some()
    })
}

#[tokio::test]
async fn with_a_password_only_the_same_account_is_connected_again() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let notch = connect(minecraft, Some(password("p"))).await.unwrap();
    setup.fake.cloud().player = Some(JEB);
    let refused = reconnect(minecraft, notch.id, Some(password("new"))).await;
    assert!(matches!(
        refused,
        Err(ConnectError::Unfit(MinecraftError::OtherAccount))
    ));
    assert_eq!(setup.fake.row().revision, notch.revision);

    setup.end_sessions_at_once();
    let restarted = setup.fixture.folders.host();
    let session = restarted.minecraft().session(notch.id).await.unwrap();
    assert_eq!(session.profile.name, "Notch");
}

#[tokio::test]
async fn the_same_player_ends_with_one_connection_in_the_old_place() {
    // Notch is the default one, and jeb_ comes after them.
    for player in [NOTCH, JEB] {
        let (setup, notch, jeb) = Setup::with_two().await;
        let old = if player == NOTCH { notch } else { jeb };
        setup.fake.cloud().player = Some(player);
        let connected = reconnect(setup.minecraft(), old, None).await.unwrap();
        assert_ne!(connected.id, old);
        assert_eq!(connected.name.as_deref(), Some(player.1));
        assert_eq!(connected.is_default, player == NOTCH);
        assert_eq!(setup.names(), ["Notch", "jeb_"]);

        assert!(is_kept(&setup, connected.id) && !is_kept(&setup, old));
        let restarted = setup.fixture.folders.host();
        for player in [NOTCH, JEB] {
            let expected = (player.1.to_string(), true);
            let played = plays(restarted.minecraft(), as_player(player)).await;
            assert_eq!(played, expected);
        }
        let default = plays(restarted.minecraft(), PlayAs::default()).await;
        assert_eq!(default.0, "Notch");
    }
}

#[tokio::test]
async fn connecting_again_without_a_password_drops_it() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let old = connect(minecraft, Some(password("p"))).await.unwrap();
    let connected = reconnect(minecraft, old.id, None).await.unwrap();
    assert_eq!(connected.protection, Protection::Server);
    assert_eq!(setup.names(), ["Notch"]);
    assert!(!is_kept(&setup, old.id));
    let (_folders, other) = other_computer();
    other.minecraft().session(connected.id).await.unwrap();
}

/// Who signs in instead, what Xbox Live says of them, and what is told then.
type Stranger = (
    Option<(&'static str, &'static str)>,
    Option<u64>,
    fn(&MinecraftError) -> bool,
);

#[tokio::test]
async fn whoever_else_signs_in_the_old_connection_stays_and_works() {
    let strangers: [Stranger; 3] = [
        (Some(JEB), None, |error| {
            matches!(error, MinecraftError::OtherAccount)
        }),
        (None, None, |error| {
            matches!(error, MinecraftError::NoMinecraft)
        }),
        // Nobody can see whose it is.
        (Some(NOTCH), Some(2_148_916_233), |error| {
            matches!(error, MinecraftError::NoXboxAccount)
        }),
    ];
    for (player, xbox_error, is_expected) in strangers {
        let (setup, notch, _) = Setup::with_two().await;
        let minecraft = setup.minecraft();
        let before = setup.stored();
        let session = minecraft.session(notch).await.unwrap();

        setup.fake.cloud().player = player;
        setup.fake.cloud().xbox_error = xbox_error;
        let refused = reconnect(minecraft, notch, None).await;
        let Err(ConnectError::Unfit(error)) = &refused else {
            panic!("{refused:?}");
        };
        assert!(is_expected(error), "{error:?}");
        assert_eq!(setup.stored(), before);

        // The session goes on, and so does the sign-in.
        let same = minecraft.session(notch).await.unwrap();
        assert_eq!(same.access_token, session.access_token);
        assert_eq!(setup.fake.cloud().renewals, 0);
        setup.fake.cloud().xbox_error = None;
        minecraft.check(notch).await.unwrap();
        let expected = ("Notch".to_string(), true);
        assert_eq!(plays(minecraft, PlayAs::default()).await, expected);
    }
}

#[tokio::test]
async fn a_player_whom_only_this_computer_knows_is_replaced_too() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    setup.fake.cloud().profile_down = true;
    let old = connect(minecraft, None).await.unwrap().id;
    setup.fake.cloud().connect_another(JEB);
    assert_eq!(setup.nameless(), old);

    // Without the name on the server it couldn't tell which one to replace, so
    // the browser isn't even opened.
    let tokens = setup.fake.cloud().tokens;
    assert!(minecraft.connection(old).await.is_ok());
    let listener = Loopback::on(0, Name::Localhost).await.unwrap();
    let pages = AnswerPages {
        signed_in: String::new(),
        denied: String::new(),
        foreign: String::new(),
    };
    let refused = minecraft
        .connect_on(
            listener,
            Some(old),
            None,
            |_| panic!("the browser opened"),
            std::future::pending(),
            pages,
        )
        .await;
    assert!(refused.is_err());
    assert_eq!(setup.fake.cloud().tokens, tokens);
    assert_eq!(setup.nameless(), old);

    setup.fake.cloud().profile_down = false;
    setup.fake.cloud().player = Some(JEB);
    let refused = reconnect(minecraft, old, None).await;
    assert!(
        matches!(
            refused,
            Err(ConnectError::Unfit(MinecraftError::OtherAccount))
        ),
        "{refused:?}"
    );
    assert_eq!(setup.fake.row().id, old);

    setup.fake.cloud().player = Some(NOTCH);
    let connected = reconnect(minecraft, old, None).await.unwrap();
    assert_ne!(connected.id, old);
    assert!(connected.is_default);
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
}

#[tokio::test]
async fn a_connection_nobody_knows_the_player_of_is_replaced_at_once() {
    let setup = Setup::new();
    setup.fake.cloud().profile_down = true;
    let old = connect(setup.minecraft(), None).await.unwrap().id;
    setup.fake.cloud().profile_down = false;

    // This computer never had a session of it.
    let (_folders, other) = other_computer();
    setup.fake.cloud().player = Some(JEB);
    let connected = reconnect(other.minecraft(), old, None).await.unwrap();
    assert_eq!(connected.id, old);
    assert_eq!(setup.names(), ["jeb_"]);

    // The next computer doesn't know either. So the old one goes even for an
    // account without Minecraft, which isn't told as a harmless refusal.
    setup.fake.cloud().rows[0].profile = None;
    let (_folders, third) = other_computer();
    setup.fake.cloud().player = None;
    let refused = reconnect(third.minecraft(), old, None).await;
    assert!(
        matches!(
            refused,
            Err(ConnectError::Minecraft(MinecraftError::NoMinecraft))
        ),
        "{refused:?}"
    );
    assert!(setup.fake.cloud().rows.is_empty());
}

#[tokio::test]
async fn a_name_that_couldnt_be_stored_leaves_both_until_a_check() {
    let (setup, notch, _) = Setup::with_two().await;
    let minecraft = setup.minecraft();
    let before = setup.stored();
    setup.fake.cloud().player = Some(NOTCH);
    setup.fake.cloud().profile_down = true;
    let failed = reconnect(minecraft, notch, None).await;
    assert!(
        matches!(
            failed,
            Err(ConnectError::Minecraft(MinecraftError::Failed(_)))
        ),
        "{failed:?}"
    );
    // The old one is as it was, and plays.
    assert_eq!(setup.stored()[..2], before);
    let new = setup.nameless();
    assert_eq!(plays(minecraft, as_player(NOTCH)).await.0, "Notch");
    let players = minecraft.offline_players();
    assert_eq!(players.len(), 2, "each of them once");

    // It is the same after Quadrant ended in between. Any computer can finish.
    setup.fake.cloud().profile_down = false;
    let (_folders, other) = other_computer();
    other.minecraft().check(new).await.unwrap();
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    assert_eq!(setup.fake.row().id, new);
    minecraft.status().await.unwrap();
    assert!(!is_kept(&setup, notch));
    assert_eq!(plays(minecraft, PlayAs::default()).await.0, "Notch");
}

#[tokio::test]
async fn quadrant_can_end_before_the_name_is_stored() {
    let (setup, notch, _) = Setup::with_two().await;
    let before = setup.stored();
    setup.fake.cloud().player = Some(NOTCH);
    let (reached, stopped) = tokio::sync::oneshot::channel();
    setup.fake.cloud().before_profile = Some(Box::new(|_| {
        let _ = reached.send(());
        // Long enough for the other side to go away.
        std::thread::sleep(std::time::Duration::from_millis(200));
    }));
    tokio::select! {
        biased;
        _ = stopped => {}
        connected = reconnect(setup.minecraft(), notch, None) => panic!("{connected:?}"),
    }
    assert_eq!(setup.stored()[..2], before);
    let new = setup.nameless();
    let restarted = setup.fixture.folders.host();
    restarted.minecraft().check(new).await.unwrap();
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    assert_eq!(setup.fake.row().id, new);
}

#[tokio::test]
async fn a_name_that_was_stored_unheard_is_no_failure() {
    let (setup, notch, _) = Setup::with_two().await;
    setup.fake.cloud().player = Some(NOTCH);
    setup.fake.cloud().profile_unheard = true;
    let connected = reconnect(setup.minecraft(), notch, None).await.unwrap();
    assert_eq!(connected.name.as_deref(), Some("Notch"));
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    assert_eq!(setup.fake.row().id, connected.id);
    assert!(!is_kept(&setup, notch));
}

#[tokio::test]
async fn with_as_many_accounts_as_there_can_be_nothing_is_lost() {
    let setup = Setup::new();
    let minecraft = setup.minecraft();
    let notch = connect(minecraft, None).await.unwrap().id;
    for name in ["b", "c", "d", "e", "f", "g", "h", "i", "j"] {
        let id: &'static str = Uuid::new_v4().to_string().leak();
        setup.fake.cloud().connect_another((id, name));
    }
    let before = setup.stored();
    let refused = reconnect(minecraft, notch, None).await;
    assert!(
        matches!(
            refused,
            Err(ConnectError::Minecraft(MinecraftError::TooManyAccounts))
        ),
        "{refused:?}"
    );
    assert_eq!(setup.stored(), before);
    minecraft.check(notch).await.unwrap();

    // With a password nothing is stored beside it, so there is room.
    let connected = reconnect(minecraft, notch, Some(password("p"))).await;
    assert_eq!(connected.unwrap().id, notch);
}

/// Connects the account again without a password and does `work` to it while
/// that finishes.
async fn meanwhile<T>(setup: &Setup, id: ConnectionId, work: impl Future<Output = T>) -> T {
    meanwhile_in_order(setup, id, work).await.0
}

/// [`meanwhile`], and whether the account was connected before `work` was done.
async fn meanwhile_in_order<T>(
    setup: &Setup,
    id: ConnectionId,
    work: impl Future<Output = T>,
) -> (T, bool) {
    let (reached, finishing) = tokio::sync::oneshot::channel();
    setup.fake.cloud().before_profile = Some(Box::new(|_| reached.send(()).unwrap()));
    let is_connected = std::cell::Cell::new(false);
    let connect = async {
        let connected = reconnect(setup.minecraft(), id, None).await;
        is_connected.set(true);
        connected
    };
    let work = async {
        finishing.await.unwrap();
        (work.await, is_connected.get())
    };
    let (connected, done) = tokio::join!(connect, work);
    assert_ne!(connected.unwrap().id, id);
    done
}

#[tokio::test]
async fn an_account_disconnected_while_it_is_connected_again_is_gone() {
    let (setup, notch, _) = Setup::with_two().await;
    setup.fake.cloud().player = Some(NOTCH);
    let minecraft = setup.minecraft();
    let disconnect = minecraft.disconnect(notch);
    let (done, after_connecting) = meanwhile_in_order(&setup, notch, disconnect).await;
    done.unwrap();
    // The user is told of both, and this is how it ended.
    assert!(after_connecting);
    assert_eq!(setup.names(), ["jeb_"]);
}

#[tokio::test]
async fn an_account_goes_by_its_old_id_too() {
    let (setup, notch, jeb) = Setup::with_two().await;
    setup.fake.cloud().player = Some(NOTCH);
    let minecraft = setup.minecraft();
    meanwhile(&setup, notch, minecraft.check(notch))
        .await
        .unwrap();
    minecraft.make_default(jeb).await.unwrap();
    minecraft.make_default(notch).await.unwrap();
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    minecraft.wardrobe(notch).await.unwrap();
    let again = reconnect(minecraft, notch, Some(password("p"))).await;
    assert_eq!(again.unwrap().id, setup.id());
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
}

#[tokio::test]
async fn a_game_can_be_started_while_its_account_is_connected_again() {
    for who in [PlayAs::default(), as_player(NOTCH)] {
        let (setup, notch, _) = Setup::with_two().await;
        setup.fake.cloud().player = Some(NOTCH);
        // It has no session in memory.
        let restarted = setup.fixture.folders.host();
        let minecraft = restarted.minecraft();
        let (reached, finishing) = tokio::sync::oneshot::channel();
        setup.fake.cloud().before_profile = Some(Box::new(|_| reached.send(()).unwrap()));
        let game = async {
            finishing.await.unwrap();
            plays(minecraft, who).await
        };
        let (connected, played) = tokio::join!(reconnect(minecraft, notch, None), game);
        connected.unwrap();
        assert_eq!(played, ("Notch".to_string(), true));
    }
}

#[tokio::test]
async fn an_account_connected_again_elsewhere_can_still_be_disconnected() {
    let (setup, notch, _) = Setup::with_two().await;
    let (_folders, other) = other_computer();
    other.minecraft().status().await.unwrap();
    setup.fake.cloud().player = Some(NOTCH);
    reconnect(setup.minecraft(), notch, None).await.unwrap();
    other.minecraft().disconnect(notch).await.unwrap();
    assert_eq!(setup.names(), ["jeb_"]);
    let gone = other.minecraft().disconnect(notch).await;
    assert!(matches!(gone, Err(MinecraftError::NotConnected)));
}

/// Notch with a connection that plays, and then another one without a name
/// that has a password. Only this computer knows whose that is.
async fn with_a_double() -> (Setup, ConnectionId, ConnectionId) {
    let setup = Setup::new();
    let works = connect(setup.minecraft(), None).await.unwrap().id;
    setup.fake.cloud().profile_down = true;
    let double = connect(setup.minecraft(), Some(password("forgotten")));
    let double = double.await.unwrap().id;
    setup.fake.cloud().profile_down = false;
    (setup, works, double)
}

#[tokio::test]
async fn a_double_that_is_gone_doesnt_stand_for_the_other_one() {
    let (setup, works, double) = with_a_double().await;
    setup.minecraft().status().await.unwrap();
    let (_folders, other) = other_computer();
    other.minecraft().disconnect(double).await.unwrap();
    let gone = setup.minecraft().disconnect(double).await;
    assert!(matches!(gone, Err(MinecraftError::NotConnected)));
    assert_eq!(setup.id(), works);
}

#[tokio::test]
async fn a_double_costs_the_other_one_nothing_before_the_same_player_signed_in() {
    let (setup, works, double) = with_a_double().await;
    let minecraft = setup.minecraft();
    setup.fake.cloud().connect_another(JEB);
    minecraft.make_default(double).await.unwrap();
    // The double, the one that plays, and jeb_.
    let before = setup.stored();
    let denied = connect_with(minecraft, Some(double), None, "error=access_denied").await;
    assert!(
        matches!(denied, Err(ConnectError::NoAnswer(_))),
        "{denied:?}"
    );
    assert_eq!(setup.stored(), before);
    setup.fake.cloud().player = Some(JEB);
    let refused = reconnect(minecraft, double, None).await;
    assert!(
        matches!(
            refused,
            Err(ConnectError::Unfit(MinecraftError::OtherAccount))
        ),
        "{refused:?}"
    );
    assert_eq!(setup.stored(), before);
    minecraft.check(works).await.unwrap();

    setup.fake.cloud().player = Some(NOTCH);
    let connected = reconnect(minecraft, double, None).await.unwrap();
    assert!(connected.is_default);
    assert_eq!(setup.id(), connected.id);
    assert_eq!(setup.names(), ["Notch", "jeb_"]);
    assert!(!is_kept(&setup, works) && !is_kept(&setup, double));
}
