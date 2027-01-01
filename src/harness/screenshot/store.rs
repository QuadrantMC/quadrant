use anyhow::Result;

use super::{Camera, NETWORK_SETTLE, SETTLE, Stage, mods::open_first_result, samples};
use crate::{pages::search::logic::ContentType, route::Route};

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

    stage.sign_in()?;
    stage.modpacks(|page, _, cx| page.preview_synced(samples::store_synced(), cx))?;
    camera.take(stage, "1.png").await?;

    stage.settle_search().await?;
    stage.search(|page, window, cx| page.select_content(ContentType::Shaders, window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "2.png").await?;

    stage.show(Route::InstalledContent)?;
    stage.timer(SETTLE).await;
    stage.installed_content(|page, _, cx| page.preview_selection(cx))?;
    camera.take(stage, "3.png").await?;

    stage.search(|page, window, cx| {
        page.select_content(ContentType::Mods, window, cx);
        page.pick_target(Some(samples::STORE_PACK.into()), window, cx);
        page.set_query("Just Enough Items", window, cx);
    })?;
    stage.settle_search().await?;
    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "4.png").await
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
