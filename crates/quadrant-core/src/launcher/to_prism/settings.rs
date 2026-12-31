//! An instance's options as Prism has them.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::ExportPart;
use crate::{
    launcher::{
        java::program_at,
        options::{InstanceOptions, split_arguments},
    },
    models::{GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, QuickPlay},
    prism::config::Config,
};

/// Whether there is something for [`ExportPart::Commands`].
pub(super) fn has_commands(options: &InstanceOptions) -> bool {
    let lines = [&options.wrapper, &options.pre_launch, &options.post_exit];
    lines.into_iter().any(is_typed)
        || options.env.as_ref().is_some_and(|env| !env.is_empty())
        || matches!(options.java, Some(JavaChoice::Path { .. }))
}

pub(super) fn is_typed(line: &Option<String>) -> bool {
    line.as_ref().is_some_and(|line| !line.trim().is_empty())
}

/// The text of `instance.cfg`. Prism follows its own settings for what isn't in
/// there.
pub(super) fn config(
    name: &str,
    options: &InstanceOptions,
    parts: &BTreeSet<ExportPart>,
) -> String {
    let mut config = Config::new();
    config.set("InstanceType", "OneSix");
    config.set("name", name);
    config.set("iconKey", "default");
    if parts.contains(&ExportPart::Settings) {
        write_settings(&mut config, options, parts);
    }
    if parts.contains(&ExportPart::Commands) {
        write_commands(&mut config, options);
    }
    config.into_text()
}

fn write_settings(config: &mut Config, options: &InstanceOptions, parts: &BTreeSet<ExportPart>) {
    let java = JavaArguments::of(options);
    let memory = [
        ("MinMemAlloc", java.min_memory),
        ("MaxMemAlloc", java.max_memory),
    ];
    write_group(
        config,
        "OverrideMemory",
        memory.map(|(key, megabytes)| (key, megabytes.map(|megabytes| megabytes.to_string()))),
    );
    let arguments = quoted(&java.others);
    write_group(config, "OverrideJavaArgs", [("JvmArgs", arguments)]);
    let window = match options.window.unwrap_or_default() {
        GameWindow::Default => [None, None, None],
        GameWindow::Size { width, height } => [
            Some("false".to_string()),
            Some(width.to_string()),
            Some(height.to_string()),
        ],
        // The closest that Prism has.
        GameWindow::Fullscreen => [Some("true".to_string()), None, None],
    };
    let keys = ["LaunchMaximized", "MinecraftWinWidth", "MinecraftWinHeight"];
    write_group(config, "OverrideWindow", keys.into_iter().zip(window));
    let zink = options.graphics == Some(GraphicsChoice::Zink);
    let fast_card = options.graphics_card == Some(GraphicsCard::Fast);
    let performance = [("UseZink", zink), ("UseDiscreteGpu", fast_card)];
    let performance = performance.map(|(key, is_on)| (key, is_on.then(|| "true".to_string())));
    write_group(config, "OverridePerformance", performance);
    let target = match &options.quick_play {
        Some(QuickPlay::Server { address }) => Some(("JoinServerOnLaunchAddress", address)),
        // Without the world there is nowhere to go.
        Some(QuickPlay::World { folder })
            if parts.contains(&ExportPart::World(folder.to_string())) =>
        {
            Some(("JoinWorldOnLaunch", folder))
        }
        _ => None,
    };
    if let Some((key, target)) = target {
        // For a world too, despite its name.
        write_group(config, "JoinServerOnLaunch", [(key, Some(target.clone()))]);
    }
}

fn write_commands(config: &mut Config, options: &InstanceOptions) {
    let java = match &options.java {
        Some(JavaChoice::Path { path }) => {
            let program = program_at(Path::new(path));
            Some(program.to_string_lossy().into_owned())
        }
        // Prism finds one itself.
        _ => None,
    };
    // Quadrant starts the game with it whatever its version is.
    let is_any = java.is_some().then(|| "true".to_string());
    let java = [("JavaPath", java), ("IgnoreJavaCompatibility", is_any)];
    write_group(config, "OverrideJavaLocation", java);
    let env = options.env.iter().flatten();
    let env: BTreeMap<_, _> = env.map(|each| (&each.name, &each.value)).collect();
    let env = (!env.is_empty()).then(|| serde_json::json!(env).to_string());
    write_group(config, "OverrideEnv", [("Env", env)]);
    let commands = [
        ("PreLaunchCommand", line(&options.pre_launch)),
        ("WrapperCommand", line(&options.wrapper)),
        ("PostExitCommand", line(&options.post_exit)),
    ];
    write_group(config, "OverrideCommands", commands);
}

/// Sets those of `values` that there are, and `switch`, without which Prism
/// goes by its own settings for all of them.
fn write_group<'a>(
    config: &mut Config,
    switch: &str,
    values: impl IntoIterator<Item = (&'a str, Option<String>)>,
) {
    let set = values.into_iter();
    let set: Vec<_> = set.filter_map(|(key, value)| Some((key, value?))).collect();
    if set.is_empty() {
        return;
    }
    config.set(switch, "true");
    for (key, value) in set {
        config.set(key, &value);
    }
}

/// The arguments for Java without those that Prism refuses to start with: it
/// wants the memory in its own settings.
struct JavaArguments {
    /// In megabytes, like the next.
    min_memory: Option<u64>,
    max_memory: Option<u64>,
    others: Vec<String>,
}

impl JavaArguments {
    fn of(options: &InstanceOptions) -> Self {
        const MIN: [&str; 2] = ["-Xms", "-XX:InitialHeapSize="];
        const MAX: [&str; 2] = ["-Xmx", "-XX:MaxHeapSize="];
        /// What Prism starts with unless it is changed there.
        const PRISMS_MIN: u64 = 512;
        const REFUSED: [&str; 2] = ["-XX:PermSize=", "-version:"];
        let mut all = Self {
            min_memory: options.min_memory,
            max_memory: options.max_memory,
            others: Vec::new(),
        };
        let typed = options.jvm_args.as_deref().unwrap_or_default();
        for argument in split_arguments(typed).unwrap_or_default() {
            let size = |of: [&str; 2]| of.iter().find_map(|name| argument.strip_prefix(name));
            // Java goes by the last one, and these come after the settings.
            if let Some(size) = size(MIN) {
                all.min_memory = megabytes(size).or(all.min_memory);
            } else if let Some(size) = size(MAX) {
                all.max_memory = megabytes(size).or(all.max_memory);
            } else if size(REFUSED).is_none() {
                all.others.push(argument);
            }
        }
        // Prism would swap them, and the game get more than it may. Without a
        // minimum it takes its own, which can be above too.
        if let Some(max) = all.max_memory {
            all.min_memory = Some(all.min_memory.unwrap_or(PRISMS_MIN).min(max));
        }
        all
    }
}

/// How much `size` is as Java reads it: `4G`, `512m`, or bytes.
fn megabytes(size: &str) -> Option<u64> {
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

/// What was typed as Prism splits it, which knows other ways to quote.
fn line(typed: &Option<String>) -> Option<String> {
    quoted(&split_arguments(typed.as_ref()?).ok()?)
}

fn quoted(arguments: &[String]) -> Option<String> {
    let quoted: Vec<_> = arguments.iter().map(|argument| quote(argument)).collect();
    (!quoted.is_empty()).then(|| quoted.join(" "))
}

fn quote(argument: &str) -> String {
    let is_split = |character: char| character.is_whitespace() || matches!(character, '"' | '\'');
    if argument.contains(is_split) {
        let escaped = argument.replace('\\', r"\\").replace('"', "\\\"");
        return format!("\"{escaped}\"");
    }
    argument.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{models::EnvVar, prism::config::ini_value};

    fn written(options: &InstanceOptions, parts: &[ExportPart]) -> String {
        let parts = parts.iter().cloned().collect();
        config("Наш, світ", options, &parts)
    }

    fn all() -> InstanceOptions {
        let text = |text: &str| Some(text.to_string());
        InstanceOptions {
            java: Some(JavaChoice::Path {
                path: "/opt/my java/bin/java".into(),
            }),
            min_memory: None,
            max_memory: Some(6144),
            jvm_args: text(r#"-Da='b "c"' -Dpath=C:\x"#),
            game_args: text("--demo"),
            env: Some(vec![EnvVar {
                name: "KEY".into(),
                value: "a=\"b\"".into(),
            }]),
            wrapper: text("gamemoderun"),
            pre_launch: text(""),
            post_exit: text("notify-send 'All done'"),
            window: Some(GameWindow::Size {
                width: 1280,
                height: 720,
            }),
            quick_play: Some(QuickPlay::World {
                folder: "Home".into(),
            }),
            graphics: Some(GraphicsChoice::Zink),
            graphics_card: Some(GraphicsCard::Fast),
            ..InstanceOptions::default()
        }
    }

    #[test]
    fn prism_starts_the_game_with_the_same_settings() {
        let home = ExportPart::World("Home".into());
        let text = written(&all(), &[ExportPart::Settings, home]);
        let value = |key| ini_value(&text, key);
        for (key, expected) in [
            ("InstanceType", "OneSix"),
            ("name", "Наш, світ"),
            ("OverrideMemory", "true"),
            ("MinMemAlloc", "512"),
            ("MaxMemAlloc", "6144"),
            ("OverrideJavaArgs", "true"),
            ("JvmArgs", r#""-Da=b \"c\"" -Dpath=C:\x"#),
            ("OverrideWindow", "true"),
            ("LaunchMaximized", "false"),
            ("MinecraftWinWidth", "1280"),
            ("MinecraftWinHeight", "720"),
            ("OverridePerformance", "true"),
            ("UseZink", "true"),
            ("UseDiscreteGpu", "true"),
            ("JoinServerOnLaunch", "true"),
            ("JoinWorldOnLaunch", "Home"),
        ] {
            assert_eq!(value(key).as_deref(), Some(expected), "{key}");
        }
        for private in ["JavaPath", "Env", "WrapperCommand", "PostExitCommand"] {
            assert_eq!(value(private), None, "only with the commands");
        }
        let text = written(&all(), &[ExportPart::Settings]);
        assert_eq!(ini_value(&text, "JoinServerOnLaunch"), None);
    }

    #[test]
    fn commands_go_along_when_they_are_asked_for() {
        assert!(has_commands(&all()));
        let text = written(&all(), &[ExportPart::Commands]);
        let value = |key| ini_value(&text, key);
        for (key, expected) in [
            ("OverrideJavaLocation", "true"),
            ("JavaPath", "/opt/my java/bin/java"),
            ("IgnoreJavaCompatibility", "true"),
            ("OverrideEnv", "true"),
            ("Env", r#"{"KEY":"a=\"b\""}"#),
            ("OverrideCommands", "true"),
            ("WrapperCommand", "gamemoderun"),
            ("PostExitCommand", "notify-send \"All done\""),
        ] {
            assert_eq!(value(key).as_deref(), Some(expected), "{key}");
        }
        assert_eq!(value("PreLaunchCommand"), None);
        assert_eq!(value("OverrideMemory"), None);
    }

    #[test]
    fn memory_among_the_arguments_goes_where_prism_wants_it() {
        let memory = |min, max, typed: &str| {
            let options = InstanceOptions {
                min_memory: min,
                max_memory: max,
                jvm_args: Some(typed.into()),
                ..InstanceOptions::default()
            };
            let text = written(&options, &[ExportPart::Settings]);
            ["MinMemAlloc", "MaxMemAlloc", "JvmArgs"].map(|key| ini_value(&text, key))
        };
        let expect =
            |values: [&str; 3]| values.map(|value| (!value.is_empty()).then(|| value.to_string()));
        let typed = "-Xmx2G -XX:+UseZGC -Xms512m -Xmx3g -version:17 -XX:PermSize=64m";
        assert_eq!(
            memory(None, Some(8192), typed),
            expect(["512", "3072", "-XX:+UseZGC"])
        );
        assert_eq!(
            memory(None, None, "-XX:InitialHeapSize=1073741824 -Xmxlots"),
            expect(["1024", "", ""])
        );
        // The defaults and the instance can say what doesn't go together.
        assert_eq!(
            memory(Some(4096), Some(2048), ""),
            expect(["2048", "2048", ""])
        );
        assert_eq!(memory(None, Some(256), ""), expect(["256", "256", ""]));
    }

    #[test]
    fn what_is_not_set_is_left_to_prism() {
        let none = InstanceOptions::default();
        assert!(!has_commands(&none));
        let text = written(&none, &[ExportPart::Settings, ExportPart::Commands]);
        assert!(
            !text.contains("Override") && !text.contains("Join"),
            "{text}"
        );
    }
}
