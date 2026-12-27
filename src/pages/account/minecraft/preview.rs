//! What only screenshot mode asks of the section, since nothing is asked of
//! Quadrant ID there.

use chrono::Utc;
use gpui::{Context, Task, Window};
use quadrant_core::account::minecraft::{Connection, MinecraftError, Protection};

use super::{
    Account, Connecting, MinecraftSection, Problem,
    dialogs::{self, Reason},
    op,
};
use crate::loadable::Loadable;

/// A state of the section worth a picture.
#[derive(Clone, Copy)]
pub enum Preview {
    Unconnected,
    Waiting,
    Connected,
    Protected,
    Locked,
    NeedsReconnect,
    NoXboxAccount,
    TurnedOff,
    SignInAgain,
}

impl MinecraftSection {
    pub fn preview(&mut self, preview: Preview, cx: &mut Context<Self>) {
        let connection = |protection| Connection {
            protection,
            revision: 1,
            needs_reconnect: matches!(preview, Preview::NeedsReconnect),
            uuid: None,
            name: (!matches!(preview, Preview::NoXboxAccount)).then(|| "Alex".into()),
            connected_at: Utc::now(),
        };
        let connection = match preview {
            Preview::Unconnected | Preview::Waiting | Preview::SignInAgain => None,
            Preview::Protected | Preview::Locked => Some(connection(Protection::Password)),
            Preview::Connected
            | Preview::NeedsReconnect
            | Preview::NoXboxAccount
            | Preview::TurnedOff => Some(connection(Protection::Server)),
        };
        self.reading = Task::ready(());
        self.refresh_failed = None;
        self.account = Loadable::Ready(match preview {
            Preview::SignInAgain => Account::SignInAgain,
            Preview::TurnedOff => Account::Off(connection),
            _ => Account::On {
                connection,
                locked: matches!(preview, Preview::Locked),
                asks_every_time: false,
            },
        });
        self.connecting = matches!(preview, Preview::Waiting).then(|| Connecting {
            waiting: true,
            cancel: Some(tokio::sync::oneshot::channel().0),
            _answer: Task::ready(()),
        });
        self.problem = matches!(preview, Preview::NoXboxAccount)
            .then(|| op::lasting(&MinecraftError::NoXboxAccount))
            .flatten()
            .map(|(text, remedy)| Problem::new(text, Some(remedy)));
        cx.notify();
    }

    /// The dialog that connects, with the fields of a password.
    pub fn preview_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::connect(Reason::Again { had_password: true }, false, window, cx);
    }

    pub fn preview_change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::change_password(window, cx);
    }
}
