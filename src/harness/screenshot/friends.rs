//! Friends and playing together, all of it made up: nothing is asked of Quadrant
//! ID, no world is open and nobody comes in.

use anyhow::{Result, ensure};
use gpui::{App, Pixels, Point, Size, point, px, size};

use super::{Camera, SETTLE, Stage, WINDOW, account::streamer_mode, samples, settings::apply};
use crate::{
    color_theme,
    i18n::Locale,
    notifications::Notifications,
    pages::invite_to_sync,
    prefs::Prefs,
    route::Route,
    social::{self, friends::FriendList, samples as people},
};

/// The smallest window there can be.
const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

/// The menu of the second friend, in a window of the usual size.
const MENU: Point<Pixels> = point(px(942.), px(546.));

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    ensure!(
        stage.update(|_, cx| social::is_shown(cx))?,
        "start it with QUADRANT_FEATURES=launcher,social,p2p"
    );
    stage.sign_in()?;
    stage.show(Route::Friends)?;
    camera.take(stage, "friends/failed.png").await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_theme = |name: &str| {
        let theme = color_theme::built_in();
        let theme = theme.iter().find(|theme| theme.id.as_str() == name);
        let color_theme = theme.map_or(base.color_theme.clone(), |theme| theme.id.clone());
        Prefs {
            color_theme,
            ..base.clone()
        }
    };
    let looks = [
        ("dark", WINDOW, base.clone()),
        ("light", WINDOW, in_theme("light")),
        ("launcher", SMALLEST, in_theme("launcher")),
        (
            "uk",
            SMALLEST,
            Prefs {
                locale: Locale::named("uk"),
                ..base.clone()
            },
        ),
        (
            "tr",
            SMALLEST,
            Prefs {
                locale: Locale::named("tr"),
                ..in_theme("light")
            },
        ),
    ];
    for (name, window, prefs) in looks {
        stage.resize(window)?;
        apply(stage, prefs)?;
        friends(stage, camera, name).await?;
        if window == WINDOW {
            menu(stage, camera, name).await?;
        }
        #[cfg(feature = "launcher")]
        if stage.update(|_, cx| social::can_play_together(cx))? {
            together::pages(stage, camera, name).await?;
        }
        elsewhere(stage, camera, name).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    stage.update(|_, cx| preview(people::friends(), cx))?;
    streamer_mode(stage, true)?;
    stage.show(Route::Friends)?;
    camera.take(stage, "friends/streamer-mode.png").await?;
    #[cfg(feature = "launcher")]
    if stage.update(|_, cx| social::can_play_together(cx))? {
        together::ways(stage, camera).await?;
        together::hidden(stage, camera).await?;
        together::instance(stage, camera).await?;
    }
    streamer_mode(stage, false)?;
    stage.sign_out()
}

fn preview(friends: quadrant_core::account::social::Friends, cx: &mut App) {
    FriendList::global(cx).update(cx, |list, cx| list.preview(friends, cx));
}

async fn friends(stage: &Stage, camera: &Camera, name: &str) -> Result<()> {
    stage.show(Route::Friends)?;
    stage.update(|_, cx| preview(people::no_friends(), cx))?;
    camera
        .take(stage, &format!("friends/none-{name}.png"))
        .await?;
    stage.update(|_, cx| preview(people::friends(), cx))?;
    camera
        .take(stage, &format!("friends/page-{name}.png"))
        .await
}

/// What can be done about a friend, and what is asked before it.
async fn menu(stage: &Stage, camera: &Camera, name: &str) -> Result<()> {
    stage.press(MENU, 1)?;
    camera
        .take(stage, &format!("friends/menu-{name}.png"))
        .await?;
    stage.press_keys("down enter")?;
    camera
        .take(stage, &format!("friends/remove-{name}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.press(MENU, 1)?;
    stage.timer(SETTLE).await;
    stage.press_keys("down down enter")?;
    camera
        .take(stage, &format!("friends/block-{name}.png"))
        .await?;
    stage.close_dialogs().await
}

/// In the notifications and the dialog that invites to a modpack.
async fn elsewhere(stage: &Stage, camera: &Camera, name: &str) -> Result<()> {
    stage.update(|window, cx| invite_to_sync(&samples::synced()[0], window, cx))?;
    camera
        .take(stage, &format!("friends/sync-invite-{name}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.update(|_, cx| {
        Notifications::global(cx).update(cx, |this, cx| {
            this.preview(people::notifications(), Vec::new(), cx)
        })
    })?;
    let bell = super::title_bar::parts("controls");
    let bell = bell.first().map(|bell| bell.center());
    let Some(bell) = bell else { return Ok(()) };
    stage.press(bell, 1)?;
    camera
        .take(stage, &format!("friends/notifications-{name}.png"))
        .await?;
    stage.press(bell, 1)?;
    stage.update(|_, cx| {
        Notifications::global(cx).update(cx, |this, cx| this.preview(Vec::new(), Vec::new(), cx))
    })
}

#[cfg(feature = "launcher")]
mod together {
    use std::time::Duration;

    use quadrant_core::{account::play::JoinBy, error::ErrorCode, events::Progress};
    use quadrant_host::play_together::{
        WayTaken,
        hosting::{HostStep, Hosting, OpenSession},
        joining::{JoinStep, Joining, PackHere},
    };

    use super::*;
    use crate::{
        harness::screenshot::play::{make_one, on_host, run},
        i18n::t,
        instances::Instances,
        pages::EntryTab,
        play_together::{Together, guest, host, preview_question},
        snackbar,
    };

    const INSTANCE: &str = "isles";

    fn show(stage: &Stage, hosting: Option<Hosting>, joining: Option<Joining>) -> Result<()> {
        stage.update(|_, cx| {
            let worlds = vec![people::world(INSTANCE)];
            Together::global(cx).update(cx, |this, cx| this.preview(worlds, hosting, joining, cx));
        })
    }

    pub async fn pages(stage: &Stage, camera: &Camera, name: &str) -> Result<()> {
        let take = async |what: &str| {
            let name = format!("play-together/{what}-{name}.png");
            camera.take(stage, &name).await
        };
        show(stage, None, None)?;
        take("open-world").await?;
        stage.update(|window, cx| preview_question(None, Ok(true), window, cx))?;
        stage.timer(Duration::from_millis(500)).await;
        take("host-way").await?;
        stage.close_dialogs().await?;

        let session = people::open_session();
        show(
            stage,
            Some(people::hosting(INSTANCE, HostStep::Opening)),
            None,
        )?;
        stage.update(|window, cx| host::show(people::world(INSTANCE), window, cx))?;
        take("host-opening").await?;
        let steps = [
            ("host", HostStep::Open(session.clone())),
            (
                "host-lost",
                HostStep::Open(OpenSession {
                    is_connected: false,
                    guests: Vec::new(),
                    ..session.clone()
                }),
            ),
            ("host-ended", HostStep::Ended(ErrorCode::RelayUnreachable)),
        ];
        for (what, step) in steps {
            show(stage, Some(people::hosting(INSTANCE, step)), None)?;
            take(what).await?;
        }
        show(stage, None, None)?;
        take("host-stopped").await?;
        stage.close_dialogs().await?;

        let playing = people::joining(JoinStep::Playing {
            instance: INSTANCE.into(),
        });
        show(stage, None, Some(playing))?;
        let code = Some(people::open_session().code);
        stage.update(|window, cx| guest::follow_link(code, window, cx))?;
        take("link").await?;
        stage.close_dialogs().await?;

        let mut changed = people::plan(PackHere::Changed);
        changed.only_on_host = vec!["my-own-mod.jar".into(), "Shaders of mine.zip".into()];
        let mut finding = people::joining(JoinStep::Finding);
        finding.world = None;
        let mut copied = people::joining(JoinStep::Ready(people::plan(PackHere::Same)));
        copied.address = Some("127.0.0.1:50123".into());
        copied.way = Some(WayTaken::Direct);
        let mut ready = people::joining(JoinStep::Ready(people::plan(PackHere::Same)));
        ready.way = Some(WayTaken::Relay);
        let plan = people::plan;
        let steps = [
            ("guest-finding", finding),
            ("guest-asking", people::joining(JoinStep::Asking)),
            (
                "guest-installs",
                people::joining(JoinStep::Ready(plan(PackHere::Missing))),
            ),
            ("guest-changed", people::joining(JoinStep::Ready(changed))),
            ("guest-has-all", ready),
            ("guest-address", copied),
            (
                "guest-installing",
                people::joining(JoinStep::Installing(plan(PackHere::Missing))),
            ),
            (
                "guest-starting",
                people::joining(JoinStep::Playing {
                    instance: INSTANCE.into(),
                }),
            ),
            (
                "guest-refused",
                people::joining(JoinStep::Ended(ErrorCode::PlayRefused)),
            ),
            (
                "guest-lost",
                people::joining(JoinStep::Ended(ErrorCode::HostUnreachable)),
            ),
        ];
        stage.update(guest::show)?;
        for (what, joining) in steps {
            show(stage, None, Some(joining))?;
            stage.update(|_, cx| {
                Together::global(cx).update(cx, |this, cx| {
                    this.preview_installed(Progress::new(0.42), cx)
                });
            })?;
            take(what).await?;
        }
        stage.close_dialogs().await?;
        let mut playing = people::joining(JoinStep::Playing {
            instance: INSTANCE.into(),
        });
        playing.way = Some(WayTaken::Direct);
        show(
            stage,
            Some(people::hosting(INSTANCE, HostStep::Open(session))),
            Some(playing),
        )?;
        take("worlds").await?;
        show(stage, None, None)?;
        stage.update(|_, cx| crate::play_together::offer(people::world(INSTANCE), cx))?;
        take("snackbar").await?;
        stage.update(|_, cx| {
            snackbar::view(cx).update(cx, |this, cx| this.preview_gone(cx));
            Together::global(cx).update(cx, |this, cx| this.preview(Vec::new(), None, None, cx))
        })
    }

    /// The questions how to connect, what both see of the way taken, and the
    /// setting, in every language and at both sizes.
    pub async fn ways(stage: &Stage, camera: &Camera) -> Result<()> {
        let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
        for (locale, name) in [
            (Locale::ENGLISH, "en"),
            (Locale::named("uk"), "uk"),
            (Locale::named("tr"), "tr"),
        ] {
            let prefs = Prefs {
                locale,
                ..base.clone()
            };
            apply(stage, prefs)?;
            for (size, window) in [("usual", WINDOW), ("smallest", SMALLEST)] {
                stage.resize(window)?;
                stage.show(Route::Friends)?;
                let take = async |what: &str| {
                    let name = format!("play-together/way-{what}-{name}-{size}.png");
                    camera.take(stage, &name).await
                };
                show(stage, None, None)?;
                stage.update(|window, cx| preview_question(None, Ok(true), window, cx))?;
                stage.timer(Duration::from_millis(500)).await;
                take("host").await?;
                stage.close_dialogs().await?;
                let by = || Some(JoinBy::Code(people::open_session().code));
                stage.update(|window, cx| preview_question(by(), Ok(true), window, cx))?;
                stage.timer(Duration::from_millis(500)).await;
                // One of the two is there in every language.
                stage.press(point(window.width / 2., window.height / 2.), 1)?;
                take("guest-picked").await?;
                stage.close_dialogs().await?;
                let unreachable = Err(ErrorCode::Network);
                let asked = [
                    ("host-only-direct", None, Ok(false)),
                    ("guest-only-direct", by(), Ok(false)),
                    ("look-failed", by(), unreachable),
                ];
                for (what, by, relayed) in asked {
                    stage.update(|window, cx| preview_question(by, relayed, window, cx))?;
                    stage.timer(Duration::from_millis(500)).await;
                    take(what).await?;
                    stage.close_dialogs().await?;
                }

                let plan = || JoinStep::Ready(people::plan(PackHere::Same));
                let mut joining = people::joining(plan());
                joining.way = Some(WayTaken::Relay);
                show(stage, None, Some(joining.clone()))?;
                stage.update(guest::show)?;
                take("ready-server").await?;
                joining.address = Some("127.0.0.1:50123".into());
                joining.way = Some(WayTaken::Direct);
                show(stage, None, Some(joining))?;
                take("address-direct").await?;
                let mut lost = people::joining(JoinStep::Playing {
                    instance: INSTANCE.into(),
                });
                lost.way = Some(WayTaken::Lost);
                show(stage, None, Some(lost))?;
                take("lost").await?;
                let ended = JoinStep::Ended(ErrorCode::PlayDirectOnly);
                show(stage, None, Some(people::joining(ended)))?;
                take("guest-refused").await?;
                let none = JoinStep::Ended(ErrorCode::PlayNoDirectWay);
                show(stage, None, Some(people::joining(none)))?;
                take("guest-none").await?;
                stage.close_dialogs().await?;

                let only_direct = HostStep::Open(OpenSession {
                    relayed: false,
                    ..people::open_session()
                });
                let steps = [
                    ("host-open", only_direct),
                    ("host-refused", HostStep::Ended(ErrorCode::PlayDirectOnly)),
                    ("host-none", HostStep::Ended(ErrorCode::PlayNoDirectWay)),
                ];
                stage.update(|window, cx| host::show(people::world(INSTANCE), window, cx))?;
                for (what, step) in steps {
                    show(stage, Some(people::hosting(INSTANCE, step)), None)?;
                    take(what).await?;
                }
                stage.close_dialogs().await?;
                show(stage, None, None)?;

                stage.show(Route::Settings)?;
                let search = |text| {
                    stage.settings(move |page, window, cx| page.preview_search(text, window, cx))
                };
                search(t("playDirectly"))?;
                take("setting").await?;
                search("".into())?;
            }
        }
        stage.resize(WINDOW)?;
        apply(stage, base)
    }

    /// The page of the instance whose game has the world.
    pub async fn instance(stage: &Stage, camera: &Camera) -> Result<()> {
        let id = make_one(stage).await?;
        let opened = id.clone();
        stage.modpacks(move |page, window, cx| {
            page.open_instance(opened, EntryTab::Worlds, window, cx)
        })?;
        stage.timer(Duration::from_secs(1)).await;
        run(stage, id.clone()).await?;
        let world = people::world(&id);
        stage.update(|_, cx| {
            Together::global(cx).update(cx, |this, cx| this.preview(vec![world], None, None, cx))
        })?;
        camera.take(stage, "play-together/instance.png").await?;
        stage.update(|_, cx| {
            Together::global(cx).update(cx, |this, cx| this.preview(Vec::new(), None, None, cx))
        })?;
        on_host(stage, |host| async move {
            host.launcher().erase(&id).await.map(|_| ())
        })
        .await?;
        stage.update(|_, cx| Instances::changed(cx))
    }

    pub async fn hidden(stage: &Stage, camera: &Camera) -> Result<()> {
        let session = HostStep::Open(people::open_session());
        show(stage, Some(people::hosting(INSTANCE, session)), None)?;
        stage.update(|window, cx| host::show(people::world(INSTANCE), window, cx))?;
        camera
            .take(stage, "play-together/host-streamer-mode.png")
            .await?;
        stage.close_dialogs().await?;
        show(stage, None, None)
    }
}
