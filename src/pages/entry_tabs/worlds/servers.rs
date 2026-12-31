//! The servers of the list. One is asked how it is while it is on screen.

use gpui::{
    Anchor, ClipboardItem, Context, Div, InteractiveElement as _, ObjectFit, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    radians,
};
use gpui_component::{Icon, h_flex, menu::DropdownMenu as _, tooltip::Tooltip};
use quadrant_core::{
    launcher::servers::{
        Server, ServerRow,
        ping::{self, ServerStatus},
    },
    models::QuickPlay,
};

use super::{
    Ping, Worlds, dialogs,
    op::{Act, Op},
    world::{play_into, tile},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    local_images::{Filling, Source},
    motion,
    ops::InFlight,
    pages::{entry_tabs::ui, pack_ui::muted},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

impl Worlds {
    /// Asks the server, unless it was since the tab was opened.
    fn ask(&mut self, address: &str, cx: &mut Context<Self>) {
        if !self.asked.insert(address.to_string()) {
            return;
        }
        let address = address.to_string();
        let task = Backend::global(cx).run(cx, {
            let address = address.clone();
            |_| async move { ping::ping(&address).await }
        });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |this, cx| {
                let ping = status.map_or(Ping::Silent, Ping::Online);
                this.pings.insert(address, ping);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_servers_head(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.is_busy(cx);
        let id = self.id.clone();
        let add = widgets::wide_button(
            "add-server",
            Tone::Control,
            t("addServerEllipsis"),
            MdIcon::Add,
            cx,
        )
        .debug_selector(|| "add-server".into())
        .map(widgets::disabled_when(busy))
        .on_click(move |_, window, cx| dialogs::describe_server(id.clone(), None, window, cx));
        ui::head(t("servers"), [add])
    }

    pub(super) fn render_server(
        &mut self,
        index: usize,
        count: usize,
        server: Server,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ask(&server.address, cx);
        let ping = self.pings.get(&server.address);
        let online = match ping {
            Some(Ping::Online(status)) => Some(status),
            _ => None,
        };
        // What it says itself is newer than what the game kept.
        let icon = online.and_then(|status| status.icon.clone());
        let icon = icon.or_else(|| server.icon.clone());
        let image = icon.and_then(|icon| {
            let source = Source::Icon(icon.into());
            self.pictures
                .update(cx, |pictures, cx| pictures.get(&source, cx))
        });
        let picture = tile(MdIcon::Computer).child(Filling {
            id: format!("server-picture-{index}").into(),
            image,
            corners: theme::radius_tile().into(),
            fit: ObjectFit::Cover,
        });
        let badge = match ping {
            None => div(),
            Some(Ping::Silent) => status_badge(None),
            Some(Ping::Online(status)) => status_badge(Some(status)),
        };
        let answered = ping.is_some();
        let badge =
            badge
                .id(("server-status", index))
                .when_some(online.map(details), |this, details| {
                    this.tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx))
                });
        let line = h_flex()
            .w_full()
            .gap_2()
            .child(
                muted(SharedString::from(server.address.clone()))
                    .min_w_0()
                    .truncate(),
            )
            .child(div().flex_none().child(motion::arriving(
                badge,
                ("server-answer", index),
                answered,
                motion::FADE,
            )));

        let busy = self.is_busy(cx);
        let into = QuickPlay::Server {
            address: server.address.clone(),
        };
        let join = play_into(
            format!("join-server-{index}"),
            t("joinServer"),
            into,
            (&self.id, self.pack.as_deref()),
            !busy,
            cx,
        );
        let row = ServerRow {
            index,
            address: server.address.clone(),
        };
        let works = InFlight::<Op>::is_any(cx, |op| {
            let on = match &op.act {
                Act::EditServer { row, .. } | Act::MoveServer { row, .. } => Some(row),
                Act::RemoveServer(row) => Some(row),
                _ => None,
            };
            op.of == self.id && on == Some(&row)
        });
        let more = ui::menu_button(
            ("more-server", index),
            Tone::Control,
            Some(&server.name),
            works,
            cx,
        )
        .debug_selector(move || format!("more-server-{index}"));
        let id = self.id.clone();
        let name = SharedString::from(server.name.clone());
        let more = more.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let move_to = |to: usize| {
                let (of, row) = (id.clone(), row.clone());
                move |_: &mut _, cx: &mut gpui::App| {
                    let act = Act::MoveServer {
                        row: row.clone(),
                        to,
                    };
                    let of = of.clone();
                    InFlight::start(Op { of, act }, cx);
                }
            };
            let up = Icon::new(MdIcon::ExpandMore).rotate(radians(std::f32::consts::PI));
            let (edited, removed) = (
                (id.clone(), server.clone(), row.clone()),
                (id.clone(), server.clone(), row.clone()),
            );
            let address = server.address.clone();
            menu.item(
                ui::entry(
                    "server-edit",
                    t("editEllipsis"),
                    None,
                    MdIcon::Edit,
                    move |window, cx| {
                        let (id, server, row) = edited.clone();
                        dialogs::describe_server(id, Some((server, row)), window, cx);
                    },
                )
                .disabled(busy),
            )
            .item(ui::entry(
                "server-address-copy",
                t("copyServerAddress"),
                None,
                MdIcon::ContentCopy,
                move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                    snackbar::show(cx, SnackbarKind::Success, t("copied"));
                },
            ))
            .item(
                ui::entry(
                    "server-up",
                    t("moveUp"),
                    None,
                    up,
                    move_to(index.saturating_sub(1)),
                )
                .disabled(busy || index == 0),
            )
            .item(
                ui::entry(
                    "server-down",
                    t("moveDown"),
                    None,
                    MdIcon::ExpandMore,
                    move_to(index + 1),
                )
                .disabled(busy || index + 1 == count),
            )
            .separator()
            .item(ui::danger_entry_unless(
                busy,
                "server-remove",
                "removeEllipsis",
                move |window, cx| {
                    let (id, server, row) = removed.clone();
                    dialogs::remove_server(id, &server, row, window, cx);
                },
            ))
        });
        ui::row(format!("server-{index}"))
            .child(picture)
            .child(ui::about(name, line))
            .child(h_flex().flex_none().gap_2().child(join).child(more))
    }
}

/// How many play on a server, or that it gave no answer.
fn status_badge(online: Option<&ServerStatus>) -> Div {
    let p = theme::palette();
    let Some(status) = online else {
        return widgets::badge(t("serverSilent"), None, p.control, p.text_soft);
    };
    let label = match status.players {
        Some((now, most)) => t_with(
            "serverPlayers",
            &[("now", &now.to_string()), ("most", &most.to_string())],
        ),
        None => t("serverOnline"),
    };
    widgets::badge(label, None, p.synced_badge_fill, p.synced_badge_text)
}

/// "Paper 1.21.1 · 34 ms": what a server calls its version, and how far away it
/// is.
fn details(status: &ServerStatus) -> SharedString {
    let time = t_with("serverTime", &[("time", &status.milliseconds.to_string())]);
    match &status.version {
        Some(version) => format!("{version} · {time}").into(),
        None => time,
    }
}
