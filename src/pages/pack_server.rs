//! The server that a modpack is for, wherever a page or a dialog names it: who
//! gives a modpack away decides whether its address goes along, and who gets one
//! sees the address before anything is installed.

use gpui::{
    App, Div, FontWeight, InteractiveElement as _, ParentElement as _, SharedString, Styled as _,
    div, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::models::{LocalModpack, PackServer};

use crate::{assets::MdIcon, i18n::t, launcher, pages::pack_ui::muted, theme, widgets};

/// The server of `modpack`, while there is something to do with it here.
pub fn of<'a>(modpack: &'a LocalModpack, cx: &App) -> Option<&'a PackServer> {
    modpack.server.as_ref().filter(|_| launcher::is_shown(cx))
}

/// "Friends · play.example.net"
pub fn in_words(server: &PackServer) -> SharedString {
    if server.name() == server.address() {
        server.address().to_string().into()
    } else {
        format!("{} · {}", server.name(), server.address()).into()
    }
}

/// The name of a server over its address, both whole: an address that is cut
/// looks like another.
pub fn about(server: &PackServer) -> Div {
    let p = theme::palette();
    let icon = Icon::new(MdIcon::Dns).size_5().text_color(p.text_soft);
    let is_named = server.name() != server.address();
    let name = div()
        .font_weight(FontWeight::BOLD)
        .child(SharedString::from(server.name().to_string()));
    let address = is_named.then(|| muted(server.address().to_string()));
    h_flex()
        .min_w_0()
        .gap_3()
        .child(div().flex_none().child(icon))
        .child(v_flex().flex_1().min_w_0().child(name).children(address))
}

/// What to know of the server that comes with a modpack from somebody else.
pub fn received(server: Option<&PackServer>, cx: &App) -> Option<Div> {
    let server = server.filter(|_| launcher::is_shown(cx))?;
    Some(
        v_flex()
            .debug_selector(|| "received-server".into())
            .w_full()
            .max_w(rems(40.))
            .gap_1()
            .child(about(server))
            .child(widgets::hint(t("packServerReceived"))),
    )
}
