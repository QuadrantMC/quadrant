//! The options an instance starts with: its own where it has some, and the
//! settings' for the rest.

use serde::{Deserialize, Serialize};

use crate::{
    Result,
    error::ErrorCode,
    models::{
        EnvVar, GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, QuickPlay, WhilePlaying,
    },
    settings::{self, Values},
};

/// What an instance chose itself. `None` follows the settings.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub java: Option<JavaChoice>,
    /// In MB, as is the other one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_memory: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_memory: Option<u64>,
    /// As typed: [`split_arguments`] reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jvm_args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<EnvVar>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_launch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_exit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<GameWindow>,
    /// The one option without a setting, since a world or a server belongs to
    /// an instance. `None` opens the title screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_play: Option<QuickPlay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graphics: Option<GraphicsChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graphics_card: Option<GraphicsCard>,
    /// What the app does, as does the next one. The CLI looks at neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub while_playing: Option<WhilePlaying>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_log: Option<bool>,
    /// Whether a world is backed up before the game starts with other mods than
    /// it was last played with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub back_up_worlds: Option<bool>,
}

/// What the game is really started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartOptions {
    pub java: JavaChoice,
    pub min_memory: Option<u64>,
    /// Unset, the version's own arguments for Java say, or else
    /// [`suggested_memory`](super::platform::suggested_memory).
    pub max_memory: Option<u64>,
    pub jvm_args: Vec<String>,
    pub game_args: Vec<String>,
    pub env: Vec<EnvVar>,
    pub wrapper: Vec<String>,
    pub pre_launch: Vec<String>,
    pub post_exit: Vec<String>,
    pub window: GameWindow,
    pub quick_play: Option<QuickPlay>,
    pub graphics: GraphicsChoice,
    pub graphics_card: GraphicsCard,
    pub back_up_worlds: bool,
}

impl InstanceOptions {
    /// What the settings in `values` say. Only the memory can be unset, which
    /// leaves it to Quadrant, and there is no [`Self::quick_play`].
    pub fn defaults(values: &Values) -> Self {
        Self {
            java: Some(settings::LAUNCHER_JAVA.read(values)),
            min_memory: settings::LAUNCHER_MIN_MEMORY.read(values),
            max_memory: settings::LAUNCHER_MAX_MEMORY.read(values),
            jvm_args: Some(settings::LAUNCHER_JVM_ARGS.read(values)),
            game_args: Some(settings::LAUNCHER_GAME_ARGS.read(values)),
            env: Some(settings::LAUNCHER_ENV.read(values)),
            wrapper: Some(settings::LAUNCHER_WRAPPER.read(values)),
            pre_launch: Some(settings::LAUNCHER_PRE_LAUNCH.read(values)),
            post_exit: Some(settings::LAUNCHER_POST_EXIT.read(values)),
            window: Some(settings::LAUNCHER_WINDOW.read(values)),
            quick_play: None,
            graphics: Some(settings::LAUNCHER_GRAPHICS.read(values)),
            graphics_card: Some(settings::LAUNCHER_GRAPHICS_CARD.read(values)),
            while_playing: Some(settings::LAUNCHER_WHILE_PLAYING.read(values)),
            open_log: Some(settings::LAUNCHER_OPEN_LOG.read(values)),
            back_up_worlds: Some(settings::LAUNCHER_BACK_UP_WORLDS.read(values)),
        }
    }

    /// Makes these the settings in `values`, whose [`Self::defaults`] they were
    /// before a change.
    pub fn save_as_defaults(self, values: &mut Values) {
        settings::LAUNCHER_JAVA.write(values, self.java.unwrap_or_default());
        settings::LAUNCHER_MIN_MEMORY.write(values, self.min_memory);
        settings::LAUNCHER_MAX_MEMORY.write(values, self.max_memory);
        settings::LAUNCHER_JVM_ARGS.write(values, self.jvm_args.unwrap_or_default());
        settings::LAUNCHER_GAME_ARGS.write(values, self.game_args.unwrap_or_default());
        settings::LAUNCHER_ENV.write(values, self.env.unwrap_or_default());
        settings::LAUNCHER_WRAPPER.write(values, self.wrapper.unwrap_or_default());
        settings::LAUNCHER_PRE_LAUNCH.write(values, self.pre_launch.unwrap_or_default());
        settings::LAUNCHER_POST_EXIT.write(values, self.post_exit.unwrap_or_default());
        settings::LAUNCHER_WINDOW.write(values, self.window.unwrap_or_default());
        settings::LAUNCHER_GRAPHICS.write(values, self.graphics.unwrap_or_default());
        settings::LAUNCHER_GRAPHICS_CARD.write(values, self.graphics_card.unwrap_or_default());
        settings::LAUNCHER_WHILE_PLAYING.write(values, self.while_playing.unwrap_or_default());
        settings::LAUNCHER_OPEN_LOG.write(values, self.open_log.unwrap_or_default());
        settings::LAUNCHER_BACK_UP_WORLDS.write(values, self.back_up_worlds.unwrap_or(true));
    }

    /// These options, and those of `others` for what isn't chosen.
    pub fn or(self, others: &Self) -> Self {
        let others = others.clone();
        Self {
            java: self.java.or(others.java),
            min_memory: self.min_memory.or(others.min_memory),
            max_memory: self.max_memory.or(others.max_memory),
            jvm_args: self.jvm_args.or(others.jvm_args),
            game_args: self.game_args.or(others.game_args),
            env: self.env.or(others.env),
            wrapper: self.wrapper.or(others.wrapper),
            pre_launch: self.pre_launch.or(others.pre_launch),
            post_exit: self.post_exit.or(others.post_exit),
            window: self.window.or(others.window),
            quick_play: self.quick_play.or(others.quick_play),
            graphics: self.graphics.or(others.graphics),
            graphics_card: self.graphics_card.or(others.graphics_card),
            while_playing: self.while_playing.or(others.while_playing),
            open_log: self.open_log.or(others.open_log),
            back_up_worlds: self.back_up_worlds.or(others.back_up_worlds),
        }
    }

    /// These options with the settings in `values` for what isn't chosen.
    pub fn resolve(&self, values: &Values) -> Result<StartOptions> {
        let chosen = self.clone();
        let line = |own: Option<String>, setting: &settings::Setting<String>| {
            split_arguments(&own.unwrap_or_else(|| setting.read(values)))
        };
        let max_memory = chosen
            .max_memory
            .or_else(|| settings::LAUNCHER_MAX_MEMORY.read(values));
        Ok(StartOptions {
            java: chosen
                .java
                .unwrap_or_else(|| settings::LAUNCHER_JAVA.read(values)),
            // The two may come from different places, and Java doesn't start
            // with more at first than it may have at most.
            min_memory: chosen
                .min_memory
                .or_else(|| settings::LAUNCHER_MIN_MEMORY.read(values))
                .map(|min| max_memory.map_or(min, |max| min.min(max))),
            max_memory,
            jvm_args: line(chosen.jvm_args, &settings::LAUNCHER_JVM_ARGS)?,
            game_args: line(chosen.game_args, &settings::LAUNCHER_GAME_ARGS)?,
            env: chosen
                .env
                .unwrap_or_else(|| settings::LAUNCHER_ENV.read(values)),
            wrapper: line(chosen.wrapper, &settings::LAUNCHER_WRAPPER)?,
            pre_launch: line(chosen.pre_launch, &settings::LAUNCHER_PRE_LAUNCH)?,
            post_exit: line(chosen.post_exit, &settings::LAUNCHER_POST_EXIT)?,
            window: chosen
                .window
                .unwrap_or_else(|| settings::LAUNCHER_WINDOW.read(values)),
            quick_play: chosen.quick_play,
            graphics: chosen
                .graphics
                .unwrap_or_else(|| settings::LAUNCHER_GRAPHICS.read(values)),
            graphics_card: chosen
                .graphics_card
                .unwrap_or_else(|| settings::LAUNCHER_GRAPHICS_CARD.read(values)),
            back_up_worlds: chosen
                .back_up_worlds
                .unwrap_or_else(|| settings::LAUNCHER_BACK_UP_WORLDS.read(values)),
        })
    }

    /// Whether every option can be used, so that a mistake shows when it is
    /// typed and not when the game starts.
    pub fn check(&self) -> Result<()> {
        let lines = [
            &self.jvm_args,
            &self.game_args,
            &self.wrapper,
            &self.pre_launch,
            &self.post_exit,
        ];
        for line in lines.into_iter().flatten() {
            split_arguments(line)?;
        }
        let env = self.env.iter().flatten().all(EnvVar::is_usable);
        let window = self.window.is_none_or(|window| window.is_usable());
        let memory = [self.min_memory, self.max_memory]
            .into_iter()
            .flatten()
            .all(|megabytes| settings::is_memory(&Some(megabytes)));
        if !(env && window && memory) {
            return Err(ErrorCode::InvalidRequest.into());
        }
        Ok(())
    }
}

/// Splits what was typed at the spaces outside of quotes. A backslash stays
/// one, as in Windows' paths, except before a quote, which it makes a part of
/// the argument.
pub fn split_arguments(typed: &str) -> Result<Vec<String>> {
    let mut arguments = Vec::new();
    let mut current: Option<String> = None;
    let mut quote = None;
    let mut characters = typed.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\0' => return Err(ErrorCode::InvalidArguments.into()),
            '\\' if characters
                .peek()
                .is_some_and(|next| matches!(next, '"' | '\'')) =>
            {
                current.get_or_insert_default().extend(characters.next());
            }
            _ if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => {
                quote = Some(character);
                current.get_or_insert_default();
            }
            _ if quote.is_none() && character.is_whitespace() => arguments.extend(current.take()),
            _ => current.get_or_insert_default().push(character),
        }
    }
    if quote.is_some() {
        return Err(ErrorCode::InvalidArguments.into());
    }
    arguments.extend(current);
    Ok(arguments)
}

/// How much `size` is as Java reads it: `4G`, `512m`, or bytes.
pub(super) fn megabytes(size: &str) -> Option<u64> {
    let number = size.trim_end_matches(|end: char| end.is_ascii_alphabetic());
    let unit = match &size[number.len()..].to_ascii_lowercase()[..] {
        "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        "t" => 1 << 40,
        _ => return None,
    };
    let bytes = number.parse::<u64>().ok()?.checked_mul(unit)?;
    Some(bytes >> 20).filter(|megabytes| *megabytes > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_are_split_as_typed() {
        for (typed, arguments) in [
            ("", &[][..]),
            ("  -Xss1M\n-Da=b ", &["-Xss1M", "-Da=b"]),
            (r#"-Da="b c" 'd "e"'"#, &["-Da=b c", r#"d "e""#]),
            (
                r"C:\Tools\run.exe \\server\x",
                &[r"C:\Tools\run.exe", r"\\server\x"],
            ),
            (r#""" \"a"#, &["", "\"a"]),
        ] {
            assert_eq!(split_arguments(typed).unwrap(), arguments, "{typed}");
        }
        for typed in ["\"a", "it's", "a\0b"] {
            assert!(split_arguments(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn an_instances_own_options_win_over_the_settings() {
        let values = json!({
            "launcherMaxMemory": 2048,
            "launcherJvmArgs": "-Da=1 -Db=2",
            "launcherGraphics": "zink",
            "launcherBackUpWorlds": false,
            "launcherEnv": [{"name": "A", "value": "1"}],
        });
        let values = values.as_object().unwrap();
        let followed = InstanceOptions::default().resolve(values).unwrap();
        assert_eq!(followed.max_memory, Some(2048));
        assert_eq!(followed.jvm_args, ["-Da=1", "-Db=2"]);
        assert_eq!(followed.graphics, GraphicsChoice::Zink);
        assert_eq!(followed.env.len(), 1);
        assert_eq!(followed.java, JavaChoice::default());
        assert!(!followed.back_up_worlds);
        let unset = InstanceOptions::default().resolve(&Values::new());
        assert!(unset.unwrap().back_up_worlds, "it is on by default");

        let own = InstanceOptions {
            min_memory: Some(4096),
            jvm_args: Some(String::new()),
            env: Some(Vec::new()),
            graphics: Some(GraphicsChoice::Default),
            back_up_worlds: Some(true),
            ..Default::default()
        };
        let own = own.resolve(values).unwrap();
        assert!(own.back_up_worlds);
        assert_eq!(own.min_memory, Some(2048));
        assert!(own.jvm_args.is_empty() && own.env.is_empty());
        assert_eq!(own.graphics, GraphicsChoice::Default);
    }

    #[test]
    fn the_settings_are_read_back_as_they_were_saved() {
        let options = InstanceOptions {
            java: Some(JavaChoice::Managed {
                vendor: crate::models::JavaVendor::Zulu,
                major: 21,
                version: None,
            }),
            min_memory: None,
            max_memory: Some(4096),
            jvm_args: Some("-Da=1".to_string()),
            game_args: Some(String::new()),
            env: Some(vec![EnvVar {
                name: "A".to_string(),
                value: "1".to_string(),
            }]),
            wrapper: Some("gamemoderun".to_string()),
            pre_launch: Some("true".to_string()),
            post_exit: Some("false".to_string()),
            window: Some(GameWindow::Fullscreen),
            quick_play: None,
            graphics: Some(GraphicsChoice::Zink),
            graphics_card: Some(GraphicsCard::Fast),
            while_playing: Some(WhilePlaying::Tray),
            open_log: Some(true),
            back_up_worlds: Some(false),
        };
        let mut values = Values::new();
        options.clone().save_as_defaults(&mut values);
        assert_eq!(InstanceOptions::defaults(&values), options);
    }

    #[test]
    fn an_option_that_can_not_work_is_refused() {
        let env = |name: &str| InstanceOptions {
            env: Some(vec![EnvVar {
                name: name.to_string(),
                value: String::new(),
            }]),
            ..Default::default()
        };
        assert!(env("A").check().is_ok());
        assert!(env("A=B").check().is_err());
        let window = InstanceOptions {
            window: Some(GameWindow::Size {
                width: 0,
                height: 480,
            }),
            ..Default::default()
        };
        assert!(window.check().is_err());
        let memory = InstanceOptions {
            max_memory: Some(1),
            ..Default::default()
        };
        assert!(memory.check().is_err());
    }
}
