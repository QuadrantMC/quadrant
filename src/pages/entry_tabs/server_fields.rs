//! The name and the address of a server as fields.

use gpui::{App, AppContext as _, Div, Entity, ParentElement as _, Styled as _, Window, div, rems};
use gpui_component::{input::InputState, v_flex};
use quadrant_core::models::PackServer;

use super::ui;
use crate::{
    i18n::{describe, t},
    widgets,
};

#[derive(Clone)]
pub struct ServerFields {
    name: Entity<InputState>,
    address: Entity<InputState>,
}

impl ServerFields {
    pub fn new(name: String, address: String, window: &mut Window, cx: &mut App) -> Self {
        let mut field = |text: String, placeholder| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(text)
                    .placeholder(placeholder)
            })
        };
        Self {
            name: field(name, t("serverNamePlaceholder")),
            address: field(address, "play.example.net".into()),
        }
    }

    fn typed(field: &Entity<InputState>, cx: &App) -> String {
        field.read(cx).value().trim().to_string()
    }

    /// What was typed, once it is a server.
    pub fn server(&self, cx: &App) -> Option<PackServer> {
        self.read(cx).ok()
    }

    fn read(&self, cx: &App) -> quadrant_core::Result<PackServer> {
        let (name, address) = (Self::typed(&self.name, cx), Self::typed(&self.address, cx));
        PackServer::new(&name, &address)
    }

    /// The fields, and what is wrong with the address once there is one.
    pub fn draw(&self, cx: &App) -> Div {
        let is_typed = !Self::typed(&self.address, cx).is_empty();
        let wrong = self.read(cx).err().filter(|_| is_typed).map(describe);
        let problem = div().min_h(rems(1.25)).children(wrong.map(widgets::note));
        let address = ui::text_field("server-address", t("quickPlayAddress"), &self.address);
        v_flex()
            .gap_4()
            .child(ui::text_field("server-name", t("serverName"), &self.name))
            .child(v_flex().gap_1().child(address).child(problem))
    }
}
