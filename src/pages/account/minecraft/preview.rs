//! What only screenshot mode asks of the section and the skins, since nothing
//! is asked of Quadrant ID or Minecraft there.

use chrono::Utc;
use gpui::{Context, Task, Window};
use quadrant_core::account::minecraft::{
    Connection, ConnectionId, MinecraftError, Protection,
    cloud_skins::SkinId,
    looks::{Cape, Look, Texture, WornSkin},
    offline_name::OfflineName,
    skin_image::{self, SkinImage, SkinModel},
    skins::Skin,
    xbox::Profile,
};
use quadrant_host::minecraft::{ConnectedAccount, Wardrobe};

use super::{
    Accounts, Connecting, HEAD_SCALE, MinecraftSection, Problem, SeenAt, Shown,
    dialogs::{self, Reason, Whose},
    op,
    picture::Picture,
};
use crate::loadable::Loadable;

/// A state of the section worth a picture.
#[derive(Clone, Copy)]
pub enum Preview {
    Unconnected,
    Waiting,
    Connected,
    Locked,
    NeedsReconnect,
    NoXboxAccount,
    TurnedOff,
    SignInAgain,
}

/// The two players that have an account here.
const PLAYERS: [&str; 2] = ["Alex", "AlexBuilds"];

fn id(player: usize) -> ConnectionId {
    let id = format!("00000000-0000-0000-0000-00000000000{player}");
    serde_json::from_value(id.into()).expect("it is an id")
}

fn connection(player: usize, protection: Protection) -> Connection {
    Connection {
        id: id(player),
        is_default: player == 0,
        protection,
        revision: 1,
        needs_reconnect: false,
        uuid: Some(id(player).0),
        name: Some(PLAYERS[player].into()),
        connected_at: Utc::now(),
    }
}

fn offline_names() -> Vec<Profile> {
    let name = OfflineName::new("LanPartyAlex").expect("it is a name");
    vec![name.profile()]
}

/// The head of a made-up player.
pub fn sample_head(look: usize) -> skin_image::Picture {
    sample(look).image.head()
}

impl MinecraftSection {
    pub fn preview(&mut self, preview: Preview, cx: &mut Context<Self>) {
        let mut first = connection(0, Protection::Server);
        let mut second = connection(1, Protection::Password);
        first.needs_reconnect = matches!(preview, Preview::NeedsReconnect);
        if matches!(preview, Preview::NoXboxAccount) {
            (second.name, second.uuid) = (None, None);
        }
        let connections = match preview {
            Preview::Unconnected | Preview::SignInAgain => Vec::new(),
            Preview::Waiting => vec![first],
            _ => vec![first, second],
        };
        let locked = matches!(preview, Preview::Locked);
        let accounts = connections.into_iter().map(|connection| {
            let look = if connection.is_default { 1 } else { 2 };
            Shown {
                head: connection
                    .uuid
                    .map(|_| Picture::new(&sample(look).image.head(), HEAD_SCALE)),
                account: ConnectedAccount {
                    password_needed: locked && connection.protection == Protection::Password,
                    connection,
                },
            }
        });
        let accounts = accounts.collect();
        self.reading = Task::ready(());
        self.refresh_failed = None;
        let accounts = match preview {
            Preview::SignInAgain => Accounts::SignInAgain,
            Preview::TurnedOff => Accounts::Off(accounts),
            _ => Accounts::On {
                accounts,
                asks_every_time: false,
                offline_names: offline_names(),
            },
        };
        self.replace(Loadable::Ready(accounts), cx);
        self.connecting = matches!(preview, Preview::Waiting).then(|| Connecting {
            waiting: true,
            again: None,
            cancel: Some(tokio::sync::oneshot::channel().0),
            _answer: Task::ready(()),
        });
        self.problems.clear();
        if matches!(preview, Preview::NoXboxAccount)
            && let Some((text, remedy)) = op::lasting(&MinecraftError::NoXboxAccount)
        {
            let seen_at = SeenAt::default();
            let problem = Problem {
                text,
                remedy,
                seen_at,
            };
            self.problems.insert(id(1), problem);
        }
        cx.notify();
    }

    pub fn preview_add_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::add_name(None, window, cx);
    }

    /// The dialog that connects, with the fields of a password.
    pub fn preview_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reason = Reason::again(&connection(1, Protection::Password), cx);
        dialogs::connect(reason, false, window, cx);
    }

    pub fn preview_change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let whose = Whose::of(&connection(1, Protection::Password), cx);
        dialogs::change_password(&whose, window, cx);
    }
}

/// Whose skins are shown, and the made-up skins, of which the first is worn and
/// all but the last are synced.
pub fn player() -> (ConnectionId, String) {
    (id(0), PLAYERS[0].into())
}

pub fn library() -> Vec<Skin> {
    (0..4).map(sample).collect()
}

pub fn wardrobe() -> Wardrobe {
    let capes = ["Migrator", "15th Anniversary"].map(|name| Cape {
        id: name.into(),
        name: name.into(),
        is_worn: false,
        texture: None,
    });
    let worn = sample(0);
    Wardrobe {
        look: Look {
            profile: Profile {
                uuid: id(0).0,
                name: PLAYERS[0].into(),
            },
            skin: Texture::at("https://textures.minecraft.net/texture/sample").map(|texture| {
                WornSkin {
                    texture,
                    model: worn.model,
                }
            }),
            capes: capes.into(),
        },
        skin: Some(worn),
        capes: Default::default(),
        is_paused: false,
    }
}

fn sample(index: usize) -> Skin {
    let (name, model, [hair, face, shirt, trousers]) = [
        (
            "Teal hoodie",
            SkinModel::Slim,
            [0x7c2d12, 0xd6a07c, 0x0f766e, 0x1e3a8a],
        ),
        (
            "Autumn",
            SkinModel::Classic,
            [0xfbbf24, 0xd6a07c, 0xb45309, 0x404040],
        ),
        (
            "Wizard",
            SkinModel::Classic,
            [0x581c87, 0xa16207, 0x6d28d9, 0x171717],
        ),
        (
            "Robot",
            SkinModel::Classic,
            [0xf8fafc, 0x94a3b8, 0xe2e8f0, 0x475569],
        ),
    ][index];
    // Where each part of a player is on a skin.
    let color = |x: u32, y: u32| match (x, y) {
        (32.., ..16) => None,
        (9 | 14, 12) => Some(0xf8fafc),
        (10 | 13, 12) => Some(0x1e293b),
        (8..16, 11..16) | (0..8 | 16..24, 12..16) => Some(face),
        (_, ..16) => Some(hair),
        (..16, 16..31) | (16..32, 48..63) => Some(trousers),
        (..16, 31) | (16..32, 63) => Some(0x262626),
        (16..40, 16..32) => Some(shirt),
        (40..56, 16..26) | (32..48, 48..58) => Some(shirt),
        (40..56, 26..32) | (32..48, 58..64) => Some(face),
        _ => None,
    };
    let pixels = (0..64 * 64).flat_map(|at| match color(at % 64, at / 64) {
        Some(color) => {
            let [_, red, green, blue] = u32::to_be_bytes(color);
            [red, green, blue, 255]
        }
        None => [0; 4],
    });
    let picture = skin_image::Picture {
        width: 64,
        height: 64,
        pixels: pixels.collect(),
    };
    let png = picture.to_png().expect("a small picture");
    let image = SkinImage::read(&png).expect("it has a skin's size");
    Skin {
        file: format!("{name}.png"),
        id: SkinId::of(&image),
        model,
        cape: None,
        is_synced: index < 3,
        image,
    }
}
