//! Asks the real window procedure what each part of the title bar is, the
//! way Windows asks it before every click: `WM_NCHITTEST`. `HTCAPTION`
//! drags the window and swallows the click; `HTCLIENT` hands the click to
//! the app. The window stays hidden; only messages to it are sent.

use anyhow::{Context as _, Result, bail, ensure};
use gpui::{Bounds, Pixels, Point, point, px};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{HTCAPTION, HTCLIENT, SendMessageW, WM_NCHITTEST},
};

use super::{Stage, title_bar::parts};
use crate::harness::stage::move_pointer;

/// A point on the title bar, and whether pressing there should drag the
/// window.
struct Probe {
    name: String,
    at: Point<Pixels>,
    drags: bool,
}

fn probes() -> Result<Vec<Probe>> {
    let bar = parts("bar");
    let [pill, cluster] = bar[..] else {
        bail!("the title bar has {} parts, not 2", bar.len());
    };
    let controls = *parts("cluster").last().context("no window controls")?;
    let middle = |bounds: Bounds<Pixels>| bounds.center();
    let mut probes = vec![
        Probe {
            name: "title pill".into(),
            at: middle(pill),
            drags: true,
        },
        Probe {
            name: "empty bar".into(),
            at: point((pill.right() + cluster.left()) / 2., middle(pill).y),
            drags: true,
        },
        Probe {
            name: "controls' padding".into(),
            at: point(controls.left() + px(4.), middle(controls).y),
            drags: false,
        },
    ];
    for (index, button) in parts("controls").into_iter().enumerate() {
        let name = ["bell", "minimize", "close"]
            .get(index)
            .map_or_else(|| format!("button {index}"), |name| name.to_string());
        probes.push(Probe {
            name,
            at: middle(button),
            drags: false,
        });
    }
    Ok(probes)
}

/// The window, for messages to it.
pub fn hwnd(stage: &Stage) -> Result<HWND> {
    stage.update(|window, _| {
        let handle = window
            .window_handle()
            .map_err(|error| anyhow::anyhow!("no window handle: {error:?}"))?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            bail!("not a Win32 window");
        };
        Ok(HWND(handle.hwnd.get() as *mut _))
    })?
}

pub fn check(stage: &Stage) -> Result<()> {
    stage.draw()?;
    let hwnd = hwnd(stage)?;
    let scale = stage.update(|window, _| window.scale_factor())?;
    let mut wrong = Vec::new();
    for probe in probes()? {
        // gpui answers from the element under its last known pointer.
        stage.update(|window, cx| move_pointer(probe.at, window, cx))?;
        // Sent outside any gpui update, so the window procedure can reach
        // the window as it does for a real hit test.
        let mut screen = POINT {
            x: (f32::from(probe.at.x) * scale) as i32,
            y: (f32::from(probe.at.y) * scale) as i32,
        };
        unsafe { ClientToScreen(hwnd, &mut screen).ok()? };
        let lparam = (screen.x & 0xffff) | ((screen.y & 0xffff) << 16);
        let code = unsafe {
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(LPARAM(lparam as isize)),
            )
        }
        .0 as u32;
        let expected = if probe.drags { HTCAPTION } else { HTCLIENT };
        let name = |code| match code {
            HTCAPTION => "HTCAPTION (drags)".to_string(),
            HTCLIENT => "HTCLIENT (clicks)".to_string(),
            other => format!("hit test code {other}"),
        };
        println!(
            "title bar hit test: {} at ({:.0}, {:.0}) -> {}",
            probe.name,
            f32::from(probe.at.x),
            f32::from(probe.at.y),
            name(code)
        );
        if code != expected {
            wrong.push(format!(
                "{} is {}, not {}",
                probe.name,
                name(code),
                name(expected)
            ));
        }
    }
    stage.park_pointer()?;
    ensure!(wrong.is_empty(), "title bar hit test: {}", wrong.join("; "));
    Ok(())
}
