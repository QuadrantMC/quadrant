//! The placeholders in a version file's arguments.

use std::path::Path;

use uuid::Uuid;

use super::{Player, Start, quick_play_feature};
use crate::{
    launcher::{manifest::VersionKind, platform::Os, rules::Feature},
    models::GameWindow,
};

/// What the names in `${}` stand for.
pub(super) struct Names(Vec<(&'static str, String)>);

impl Names {
    pub fn new(start: &Start<'_>) -> Self {
        let Start { shared, game, .. } = start;
        let version = &game.version;
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let separator = match game.platform.os {
            Os::Windows => ";",
            _ => ":",
        };
        let jars = game.libraries.iter().map(|library| &library.job.path);
        let jars: Vec<_> = jars
            .chain([&game.client_jar])
            .map(|jar| text(jar))
            .collect();

        let (name, uuid, token) = match start.player {
            Player::Online(session) => (
                session.profile.name.as_str(),
                session.profile.uuid,
                session.access_token.expose(),
            ),
            Player::Offline(profile) => (profile.name.as_str(), profile.uuid, "0"),
            Player::Demo => ("Player", DEMO_PLAYER, "0"),
        };
        let uuid = uuid.simple().to_string();
        let mut names = vec![
            ("auth_player_name", name.to_string()),
            ("auth_uuid", uuid.clone()),
            ("auth_access_token", token.to_string()),
            ("auth_session", format!("token:{token}:{uuid}")),
            ("user_type", "msa".to_string()),
            ("user_properties", "{}".to_string()),
            // For Microsoft's statistics.
            ("clientid", String::new()),
            ("auth_xuid", String::new()),
            ("version_name", version.id.clone()),
            ("version_type", kind_name(version.kind).to_string()),
            ("game_directory", text(start.game_folder)),
            ("assets_root", text(&game.assets.root)),
            ("assets_index_name", game.assets.index.clone()),
            (
                "game_assets",
                text(&game.assets.game_assets(start.game_folder)),
            ),
            ("natives_directory", text(&game.natives)),
            ("library_directory", text(&shared.libraries())),
            ("classpath_separator", separator.to_string()),
            ("classpath", jars.join(separator)),
            ("launcher_name", "Quadrant".to_string()),
            ("launcher_version", env!("CARGO_PKG_VERSION").to_string()),
        ];
        if let GameWindow::Size { width, height } = start.options.window {
            names.push(("resolution_width", width.to_string()));
            names.push(("resolution_height", height.to_string()));
        }
        if let Some(quick_play) = &start.options.quick_play {
            let (feature, target) = quick_play_feature(quick_play);
            let name = match feature {
                Feature::QuickPlayWorld => "quickPlaySingleplayer",
                _ => "quickPlayMultiplayer",
            };
            names.push((name, target.to_string()));
        }
        Self(names)
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(known, _)| *known == name);
        found.map(|(_, value)| value.as_str())
    }

    /// `argument` with every known name replaced. What a name stands for isn't
    /// looked at again, so a world can be called `${classpath}`.
    pub fn fill(&self, argument: &str) -> String {
        let mut filled = String::new();
        let mut rest = argument;
        while let Some((before, after)) = rest.split_once("${") {
            filled.push_str(before);
            match after.split_once('}') {
                Some((name, after)) if self.get(name).is_some() => {
                    filled.push_str(self.get(name).unwrap_or_default());
                    rest = after;
                }
                _ => {
                    filled.push_str("${");
                    rest = after;
                }
            }
        }
        filled + rest
    }
}

/// The UUID that the game itself gives an offline player called Player.
const DEMO_PLAYER: Uuid = Uuid::from_u128(0xa01e3843_e521_3998_958a_f459800e4d11);

fn kind_name(kind: VersionKind) -> &'static str {
    match kind {
        VersionKind::Release => "release",
        VersionKind::Snapshot => "snapshot",
        VersionKind::OldBeta => "old_beta",
        VersionKind::OldAlpha => "old_alpha",
        VersionKind::Unknown => "unknown",
    }
}
