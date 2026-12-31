//! The command that starts the game.
//!
//! [`GameCommand::new`] puts it together from everything that was installed.
//! It has the player's access token in its arguments, since the game takes it
//! no other way. So `Debug` hides it, and what the game prints has to go
//! through [`GameCommand::redact`] before anybody sees or keeps it.

mod names;
mod variables;

use std::{
    borrow::Cow,
    fmt,
    path::{Path, PathBuf},
};

use super::{
    install::Installed,
    java::Java,
    options::StartOptions,
    platform::{Arch, Os, Platform, suggested_memory, total_memory},
    recording::Recording,
    rules::{Feature, Features},
    shared::Shared,
    version::{Argument, Version, arguments_for},
};
use crate::{
    Result,
    account::minecraft::{
        secret::Secret,
        xbox::{MinecraftSession, Profile},
    },
    error::ErrorCode,
    models::{EnvVar, GameWindow, GraphicsChoice, QuickPlay},
};
use names::Names;
pub use variables::{Variables, is_quadrants};

/// Who plays.
#[derive(Debug, Clone, Copy)]
pub enum Player<'a> {
    Online(&'a MinecraftSession),
    /// Somebody who has proven on this computer that the game is theirs, while
    /// there is no network. No server lets them in.
    Offline(&'a Profile),
    /// Anybody, in the demo that the game itself limits.
    Demo,
}

/// Everything a start of the game follows from.
#[derive(Debug, Clone)]
pub struct Start<'a> {
    pub shared: &'a Shared,
    pub game: &'a Installed,
    /// The Java and the variables of [`graphics::prepare`](super::graphics::prepare).
    pub java: &'a Java,
    pub env: &'a [EnvVar],
    pub options: &'a StartOptions,
    pub player: Player<'a>,
    pub instance: Named<'a>,
    /// The instance's `minecraft` folder.
    pub game_folder: &'a Path,
    pub recording: Option<&'a Recording>,
}

/// What an instance is called, and its own folder.
#[derive(Debug, Clone, Copy)]
pub struct Named<'a> {
    pub name: &'a str,
    pub id: &'a str,
    pub folder: &'a Path,
}

/// A program and what it is started with.
#[derive(Clone, PartialEq, Eq)]
pub struct GameCommand {
    /// Java, or the user's wrapper around it.
    pub program: PathBuf,
    pub arguments: Vec<String>,
    /// On top of the environment that Quadrant runs in.
    pub env: Vec<EnvVar>,
    pub folder: PathBuf,
    /// What the commands around the game get too. They are in [`Self::env`].
    pub variables: Variables,
    token: Option<Secret>,
}

impl fmt::Debug for GameCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let arguments = self.arguments.iter().map(|argument| self.redact(argument));
        f.debug_struct("GameCommand")
            .field("program", &self.program)
            .field("arguments", &arguments.collect::<Vec<_>>())
            .field("env", &self.env)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

/// The class that starts Minecraft since 1.6. It knows `--demo`, a size for the
/// window and a server to join. Everything older knows none of them.
const MODERN_MAIN: &str = "net.minecraft.client.main.Main";

/// What starts Forge up to 1.12.
const LAUNCHWRAPPER: &str = "net.minecraft.launchwrapper.Launch";

/// Whether the game can open `quick_play` by itself. Joining a server works
/// since 1.6, and opening a world since 1.20. Otherwise the game starts at its
/// title screen.
pub fn supports_quick_play(version: &Version, platform: &Platform, quick_play: &QuickPlay) -> bool {
    let (feature, _) = quick_play_feature(quick_play);
    let features = Features::from([feature]);
    let with = arguments_for(&version.game_arguments, platform, &features).len();
    let without = arguments_for(&version.game_arguments, platform, &Features::new()).len();
    with > without
        || matches!(quick_play, QuickPlay::Server { .. })
            && version.minecraft_main_class == MODERN_MAIN
}

fn quick_play_feature(quick_play: &QuickPlay) -> (Feature, &str) {
    match quick_play {
        QuickPlay::World { folder } => (Feature::QuickPlayWorld, folder),
        QuickPlay::Server { address } => (Feature::QuickPlayServer, address),
    }
}

impl GameCommand {
    pub fn new(start: &Start<'_>) -> Result<Self> {
        let Start { game, options, .. } = start;
        let version = &game.version;
        let is_modern = version.minecraft_main_class == MODERN_MAIN;
        if matches!(start.player, Player::Demo)
            && (!is_modern || version.main_class == LAUNCHWRAPPER)
        {
            // What is older would start as the full game, and Forge up to 1.12
            // ends on purpose when it is asked for the demo.
            return Err(ErrorCode::DemoUnavailable.into());
        }
        let names = Names::new(start);
        let mut arguments = memory(version, options, &game.platform);
        let variables = variables(start, &arguments);
        let own_arguments = variables.fill(&options.jvm_args);

        arguments.extend(java_arguments(version, &game.platform, &names));
        if let (Some(config), Some(path)) = (&version.log_config, &game.log_config) {
            let argument = config.argument.replace("${path}", &path.to_string_lossy());
            arguments.push(argument);
        }
        // Only Log4j 2.10 and later look at it. See `log_config`.
        arguments.push("-Dlog4j2.formatMsgNoLookups=true".to_string());
        arguments.extend(start.recording.map(Recording::argument));
        arguments.extend(own_arguments);
        arguments.push(version.main_class.clone());
        arguments.extend(game_arguments(start, &names, is_modern));
        arguments.extend(variables.fill(&options.game_args));

        let mut env = Vec::new();
        if game.platform.os == Os::Windows && length(&arguments) > MAX_WINDOWS {
            env.extend(take_classpath(&mut arguments));
        }
        env.extend(start.env.iter().chain(variables.all()).cloned());
        env.retain(|variable: &EnvVar| {
            let overridden = |own: &EnvVar| own.name.eq_ignore_ascii_case(&variable.name);
            !options.env.iter().any(overridden)
        });
        env.extend(options.env.iter().cloned());

        let mut program = start.java.program.clone();
        let wrapper = variables.fill_command(&options.wrapper, &options.env);
        if let Some((wrapper, wrapper_arguments)) = wrapper.split_first() {
            let java = program.to_string_lossy().into_owned();
            let before = wrapper_arguments.iter().cloned().chain([java]);
            arguments = before.chain(arguments).collect();
            program = wrapper.into();
        }
        Ok(Self {
            program,
            arguments,
            env,
            folder: start.game_folder.to_path_buf(),
            variables,
            token: match start.player {
                Player::Online(session) => Some(session.access_token.clone()),
                _ => None,
            },
        })
    }

    /// See [`Recording::hide`].
    pub fn hide_token_in(&self, recording: &Recording) -> Result<bool> {
        recording.hide(self.token.as_ref().map(Secret::expose))
    }

    /// `text` without the player's access token.
    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match self.token.as_ref().map(Secret::expose) {
            Some(token) if !token.is_empty() && text.contains(token) => {
                text.replace(token, "********").into()
            }
            _ => text.into(),
        }
    }
}

/// `memory` are the arguments for Java that say how much it gets.
fn variables(start: &Start<'_>, memory: &[String]) -> Variables {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let Named { name, id, folder } = start.instance;
    let known = Variables::new(vec![
        ("INST_NAME", name.to_string()),
        ("INST_ID", id.to_string()),
        ("INST_DIR", text(folder)),
        ("INST_MC_DIR", text(start.game_folder)),
        ("INST_JAVA", text(&start.java.program)),
    ]);
    let own = known.fill(&start.options.jvm_args);
    let arguments: Vec<_> = memory.iter().chain(&own).map(String::as_str).collect();
    known.with(vec![("INST_JAVA_ARGS", arguments.join(" "))])
}

fn memory(version: &Version, options: &StartOptions, platform: &Platform) -> Vec<String> {
    let is_untouched =
        options.min_memory.is_none() && options.max_memory.is_none() && options.jvm_args.is_empty();
    if is_untouched && !version.default_jvm_arguments.is_empty() {
        let arguments = &version.default_jvm_arguments;
        let arguments = arguments_for(arguments, platform, &Features::new());
        return arguments.into_iter().map(String::from).collect();
    }
    let max = options.max_memory.unwrap_or_else(|| {
        let suggested = suggested_memory(total_memory());
        // More doesn't fit into a program for 32 bits.
        let suggested = if matches!(platform.arch, Arch::X86 | Arch::Arm) {
            suggested.min(1024)
        } else {
            suggested
        };
        suggested.max(options.min_memory.unwrap_or(0))
    });
    let min = options.min_memory.map(|min| format!("-Xms{min}M"));
    min.into_iter().chain([format!("-Xmx{max}M")]).collect()
}

/// What Mojang's launcher gives Java for the versions before 1.13, whose files
/// don't say.
const OLD_JAVA_ARGUMENTS: [&str; 5] = [
    "-Djava.library.path=${natives_directory}",
    "-Dminecraft.launcher.brand=${launcher_name}",
    "-Dminecraft.launcher.version=${launcher_version}",
    "-cp",
    "${classpath}",
];

fn java_arguments(version: &Version, platform: &Platform, names: &Names) -> Vec<String> {
    let own = arguments_for(&version.jvm_arguments, platform, &Features::new());
    let mut arguments = Vec::new();
    if !own.iter().any(|argument| argument.contains("${classpath}")) {
        if platform.os == Os::Windows {
            // Drivers know the game by these.
            arguments.push("-XX:HeapDumpPath=MojangTricksIntelDriversForPerformance_javaw.exe_minecraft.exe.heapdump");
            arguments.extend(["-Dos.name=Windows 10", "-Dos.version=10.0"]);
        }
        if platform.arch == Arch::X86 {
            arguments.push("-Xss1M");
        }
        arguments.extend(OLD_JAVA_ARGUMENTS);
    }
    arguments.extend(own);
    // Forge names the game's own jar this way to leave it out, since it brings
    // a patched one. Mojang's launcher has a copy for every loader.
    let jar = format!("{}.jar", version.minecraft);
    let arguments = arguments.into_iter();
    arguments
        .map(|argument| names.fill(&argument.replace("${version_name}.jar", &jar)))
        .collect()
}

fn game_arguments(start: &Start<'_>, names: &Names, is_modern: bool) -> Vec<String> {
    let Start { game, options, .. } = start;
    let version = &game.version;
    let mut features = Features::new();
    let is_demo = matches!(start.player, Player::Demo);
    if is_demo {
        features.insert(Feature::Demo);
    }
    if let GameWindow::Size { .. } = options.window {
        features.insert(Feature::CustomResolution);
    }
    if let Some(quick_play) = &options.quick_play {
        features.insert(quick_play_feature(quick_play).0);
    }
    let line = version.legacy_arguments.as_deref().unwrap_or_default();
    let listed = arguments_for(&version.game_arguments, &game.platform, &features);
    let mut arguments: Vec<_> = line
        .split_whitespace()
        .chain(listed)
        .map(|argument| names.fill(argument))
        .collect();
    if !is_modern {
        return arguments;
    }

    // Forge up to 1.12 takes an option without a value for one whose value comes
    // next, and forgets the last one unless it is there twice.
    let is_old_forge = version.main_class == LAUNCHWRAPPER;
    // What 1.6 to 1.12 can do although their files don't say so.
    let mut add = |name: &str, values: &[&str]| {
        if !arguments.iter().any(|argument| argument == name) {
            arguments.push(name.to_string());
            if values.is_empty() && is_old_forge {
                arguments.push(name.to_string());
            }
            arguments.extend(values.iter().map(|value| value.to_string()));
        }
    };
    if is_demo {
        add("--demo", &[]);
    }
    match options.window {
        GameWindow::Default => {}
        GameWindow::Fullscreen => add("--fullscreen", &[]),
        GameWindow::Size { width, height } => {
            add("--width", &[&width.to_string()]);
            add("--height", &[&height.to_string()]);
        }
    }
    // Minecraft 26 draws with Vulkan first, and Zink is only for its OpenGL. A
    // version that doesn't know the option yet passes over it.
    const BACKEND: &str = "--graphicsBackend";
    let chosen = |argument: &String| argument.starts_with(BACKEND);
    if options.graphics == GraphicsChoice::Zink
        && version.java.major >= 25
        && !options.game_args.iter().any(chosen)
    {
        add(BACKEND, &["opengl"]);
    }
    match &options.quick_play {
        Some(QuickPlay::Server { address }) if !knows_quick_play(&version.game_arguments) => {
            let (host, port) = host_and_port(address);
            add("--server", &[host]);
            add("--port", &[port]);
        }
        Some(wanted) if !supports_quick_play(version, &game.platform, wanted) => {
            log::warn!(
                "Minecraft {} can't open a world by itself",
                version.minecraft
            );
        }
        _ => {}
    }
    arguments
}

fn knows_quick_play(arguments: &[Argument]) -> bool {
    arguments.iter().any(|argument| match argument {
        Argument::Conditional { value, .. } => {
            value.iter().any(|value| value == "--quickPlayMultiplayer")
        }
        Argument::Plain(_) => false,
    })
}

/// Splits `host`, `host:port`, `[v6]:port` or a bare IPv6 address.
fn host_and_port(address: &str) -> (&str, &str) {
    const PORT: &str = "25565";
    let address = address.trim();
    if let Some((host, rest)) = address
        .strip_prefix('[')
        .and_then(|address| address.split_once(']'))
    {
        return (host, rest.strip_prefix(':').unwrap_or(PORT));
    }
    match address.split_once(':') {
        Some((host, port)) if !port.is_empty() && !port.contains(':') => (host, port),
        Some((host, "")) => (host, PORT),
        _ => (address, PORT),
    }
}

/// Windows takes 32767 characters, and some of them go to the wrapper and to
/// quotes.
const MAX_WINDOWS: usize = 30_000;

/// How long `arguments` are in one line, each with a space and quotes.
fn length(arguments: &[String]) -> usize {
    let lengths = arguments
        .iter()
        .map(|argument| argument.encode_utf16().count() + 3);
    lengths.sum()
}

/// Takes the classpath, which is most of the line, out of `arguments` and into
/// the variable where Java looks for it otherwise. Every version of Java does,
/// while only those since 9 can read arguments from a file.
fn take_classpath(arguments: &mut Vec<String>) -> Option<EnvVar> {
    let at = arguments.iter().position(|argument| argument == "-cp")?;
    let value = arguments.drain(at..at + 2).nth(1)?;
    Some(EnvVar {
        name: "CLASSPATH".to_string(),
        value,
    })
}

#[cfg(test)]
mod tests;
