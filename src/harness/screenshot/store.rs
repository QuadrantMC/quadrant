use anyhow::{Result, ensure};

use super::{Camera, NETWORK_SETTLE, SETTLE, Stage, mods::open_first_result, samples};
use crate::{
    launcher, pages::search::logic::ContentType, route::Route, social, social::friends::FriendList,
};

/// The pictures in `Screenshots/`, which the README, the store listings and
/// the website show. `scripts/store-screenshots.sh`, on Windows
/// `scripts\store-screenshots.ps1`, makes their sandbox. The search results are
/// the providers' live ones.
pub async fn published(stage: &Stage, camera: &Camera) -> Result<()> {
    #[cfg(windows)]
    enlarge::to_published_size(stage)?;
    // 1316x722 inside the 20 pixels of shadow on each side.
    #[cfg(not(windows))]
    stage.resize(gpui::size(gpui::px(1356.), gpui::px(762.)))?;
    stage.settle_layout().await?;

    ensure!(
        stage.update(|_, cx| launcher::is_shown(cx) && social::is_shown(cx))?,
        "start it with QUADRANT_FEATURES=launcher,social,p2p"
    );
    stage.sign_in()?;
    #[cfg(feature = "launcher")]
    play_some(stage).await?;
    stage.modpacks(|page, _, cx| page.preview_synced(samples::store_synced(), cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "1.png").await?;

    stage.open_details(samples::STORE_FRIENDS_PACK)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "5.png").await?;
    stage.modpacks(|page, _, cx| page.back(cx))?;

    stage.settle_search().await?;
    let search = |query: &'static str| {
        stage.search(move |page, window, cx| {
            page.select_content(ContentType::Mods, window, cx);
            page.pick_target(Some(samples::STORE_FRIENDS_PACK.into()), window, cx);
            page.set_query(query, window, cx);
        })
    };
    search("")?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "2.png").await?;

    stage.show(Route::InstalledContent)?;
    stage.timer(SETTLE).await;
    stage.installed_content(|page, _, cx| page.preview_selection(cx))?;
    camera.take(stage, "3.png").await?;

    stage.show(Route::Search)?;
    search("Distant Horizons")?;
    stage.timer(NETWORK_SETTLE).await;
    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "4.png").await?;

    stage.show(Route::Friends)?;
    stage.update(|_, cx| {
        FriendList::global(cx).update(cx, |list, cx| list.preview(samples::store_friends(), cx));
    })?;
    camera.take(stage, "6.png").await
}

/// Gives the modpacks games of their own that were played.
#[cfg(feature = "launcher")]
async fn play_some(stage: &Stage) -> Result<()> {
    use chrono::{TimeDelta, Utc};
    use quadrant_core::{
        launcher::{
            instance::{Instance, InstanceLoader, LoaderVersion, NewInstance},
            options::InstanceOptions,
        },
        models::ModLoader,
    };

    super::play::on_host(stage, |host| async move {
        let launcher = host.launcher();
        for (pack, version, kind, hours_ago, hours) in [
            (
                samples::STORE_FRIENDS_PACK,
                "1.21.1",
                ModLoader::NeoForge,
                2,
                46,
            ),
            ("Cozy Survival", "1.21.1", ModLoader::Fabric, 27, 18),
        ] {
            let made = launcher.create(NewInstance {
                name: pack.into(),
                minecraft_version: version.into(),
                loader: Some(InstanceLoader {
                    kind,
                    version: LoaderVersion::Latest,
                }),
                options: InstanceOptions::default(),
            })?;
            let id = made.id().to_string();
            launcher.edit(&id, |instance: &mut Instance| {
                instance.played(Utc::now() - TimeDelta::hours(hours_ago), hours * 3600);
            })?;
            launcher.apply_modpack(&id, pack, false).await?;
            launcher.bind_modpack(pack, Some(&id))?;
        }
        Ok(())
    })
    .await?;
    stage.update(|_, cx| crate::instances::Instances::changed(cx))
}

/// Linux's script gives its screen a scale of 1.75. Here the window is told
/// that it moved to such a screen, whatever the real one is: GitHub's runners
/// have a small one without a scale, and the stores refuse pictures of that
/// size.
#[cfg(windows)]
mod enlarge {
    use anyhow::{Result, ensure};
    use windows::Win32::{
        Foundation::{LPARAM, RECT, WPARAM},
        UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING,
            SWP_NOZORDER, SendMessageW, SetWindowPos, WM_DPICHANGED,
        },
    };

    use super::super::{Stage, hit_test::hwnd};

    const DPI: usize = 168;
    /// 1316x722 at that scale.
    const SIZE: (i32, i32) = (2303, 1263);

    pub fn to_published_size(stage: &Stage) -> Result<()> {
        let hwnd = hwnd(stage)?;
        // Sent outside any gpui update, as in `hit_test`.
        let (mut window, mut client) = (RECT::default(), RECT::default());
        unsafe {
            GetWindowRect(hwnd, &mut window)?;
            SendMessageW(
                hwnd,
                WM_DPICHANGED,
                Some(WPARAM(DPI << 16 | DPI)),
                Some(LPARAM(&raw const window as isize)),
            );
            GetWindowRect(hwnd, &mut window)?;
            GetClientRect(hwnd, &mut client)?;
            let width = SIZE.0 + (window.right - window.left) - client.right;
            let height = SIZE.1 + (window.bottom - window.top) - client.bottom;
            // Without SWP_NOSENDCHANGING, Windows keeps it as small as the screen.
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSENDCHANGING | SWP_NOZORDER;
            SetWindowPos(hwnd, None, 0, 0, width, height, flags)?;
            GetClientRect(hwnd, &mut client)?;
        }
        ensure!(
            (client.right, client.bottom) == SIZE,
            "the window is {}x{}, not {SIZE:?}",
            client.right,
            client.bottom
        );
        Ok(())
    }
}
