//! The options that say how an instance starts.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use clap::{Args, ValueEnum};
use quadrant_core::{
    launcher::{
        instance::{InstanceLoader, LoaderVersion},
        java::major_of,
        loaders,
        options::InstanceOptions,
    },
    models::{
        EnvVar, GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, JavaVendor, ModLoader,
        QuickPlay,
    },
};

const LOADER_HELP: &str = "none, fabric, forge, neoforge, quilt, legacy-fabric, ornithe or babric";

#[derive(Debug, Args)]
pub struct LoaderChoice {
    /// none, fabric, forge, neoforge, quilt, legacy-fabric, ornithe or babric
    #[arg(long, value_parser = loader)]
    loader: Option<Loader>,
    /// latest, recommended, or a version. `latest` is looked for again at every
    /// start.
    #[arg(long, value_name = "VERSION")]
    loader_version: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Loader(Option<ModLoader>);

fn loader(raw: &str) -> Result<Loader, String> {
    if raw.trim().eq_ignore_ascii_case("none") {
        return Ok(Loader(None));
    }
    match ModLoader::from(raw.to_string()) {
        kind if loaders::OFFERED.contains(&kind) => Ok(Loader(Some(kind))),
        _ => Err(format!("expected {LOADER_HELP}")),
    }
}

fn loader_version(raw: &str) -> LoaderVersion {
    match raw {
        "latest" => LoaderVersion::Latest,
        "recommended" => LoaderVersion::Recommended,
        version => LoaderVersion::Exact {
            version: version.to_string(),
        },
    }
}

impl LoaderChoice {
    pub fn new_loader(&self) -> Result<Option<InstanceLoader>> {
        let mut loader = None;
        self.change(&mut loader)?;
        Ok(loader)
    }

    pub fn change(&self, loader: &mut Option<InstanceLoader>) -> Result<()> {
        if let Some(Loader(kind)) = self.loader {
            // A version of one loader is none of another.
            let same = loader.take().filter(|loader| Some(loader.kind) == kind);
            *loader = same.or_else(|| {
                kind.map(|kind| InstanceLoader {
                    kind,
                    version: LoaderVersion::Latest,
                })
            });
        }
        if let Some(version) = &self.loader_version {
            let loader = loader.as_mut();
            let loader = loader.ok_or_else(|| anyhow!("--loader-version needs a --loader"))?;
            loader.version = loader_version(version);
        }
        Ok(())
    }
}

/// An option of an instance, by the name of its argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Named {
    Java,
    MinMemory,
    MaxMemory,
    JvmArgs,
    GameArgs,
    Env,
    Wrapper,
    PreLaunch,
    PostExit,
    Window,
    QuickPlay,
    Graphics,
    GraphicsCard,
    BackUpWorlds,
}

#[derive(Debug, Args, Default)]
#[command(next_help_heading = "How it starts [default: what the settings say]")]
pub struct Choices {
    /// auto, or zulu-auto to prefer a vendor, a major version such as 21, one
    /// of a vendor such as zulu-21, semeru-21, temurin-21 or mojang-21, one
    /// release that isn't updated such as temurin-21.0.5, or the path of a Java
    #[arg(long, value_name = "JAVA")]
    java: Option<String>,
    /// In MB.
    #[arg(long, value_name = "MB")]
    min_memory: Option<u64>,
    /// In MB.
    #[arg(long, value_name = "MB")]
    max_memory: Option<u64>,
    /// More arguments for Java, in one string.
    #[arg(long, value_name = "ARGS", allow_hyphen_values = true)]
    jvm_args: Option<String>,
    /// More arguments for the game, in one string.
    #[arg(long, value_name = "ARGS", allow_hyphen_values = true)]
    game_args: Option<String>,
    /// A variable for the game, next to those it has. Without a value it goes.
    #[arg(long, value_name = "NAME[=VALUE]")]
    env: Vec<String>,
    /// A command that starts the game's, such as `gamemoderun`.
    #[arg(long, value_name = "COMMAND")]
    wrapper: Option<String>,
    /// A command to run before the game. If it fails, the game doesn't start.
    #[arg(long, value_name = "COMMAND")]
    pre_launch: Option<String>,
    /// A command to run after the game.
    #[arg(long, value_name = "COMMAND")]
    post_exit: Option<String>,
    /// default, fullscreen, or a size such as 1280x720
    #[arg(long, value_parser = window)]
    window: Option<GameWindow>,
    /// Open this world, by its folder in `saves`.
    #[arg(long, value_name = "FOLDER", conflicts_with = "server")]
    world: Option<String>,
    /// Join this server.
    #[arg(long, value_name = "ADDRESS")]
    server: Option<String>,
    /// default, or zink for OpenGL on Vulkan
    #[arg(long, value_parser = graphics)]
    graphics: Option<GraphicsChoice>,
    /// default, or fast for the fast one of a computer that has two
    #[arg(long, value_parser = graphics_card)]
    graphics_card: Option<GraphicsCard>,
    /// on, or off to start with changed mods without backing up the worlds
    #[arg(long, value_name = "on|off", value_parser = on_or_off)]
    back_up_worlds: Option<bool>,
    /// Follow the settings again for these options.
    #[arg(long, value_name = "OPTION", value_delimiter = ',')]
    unset: Vec<Named>,
}

fn window(raw: &str) -> Result<GameWindow, String> {
    match raw {
        "default" => return Ok(GameWindow::Default),
        "fullscreen" => return Ok(GameWindow::Fullscreen),
        _ => {}
    }
    raw.split_once('x')
        .and_then(|(width, height)| {
            Some(GameWindow::Size {
                width: width.parse().ok()?,
                height: height.parse().ok()?,
            })
        })
        .ok_or_else(|| "expected default, fullscreen or a size such as 1280x720".to_string())
}

fn graphics(raw: &str) -> Result<GraphicsChoice, String> {
    match raw {
        "default" => Ok(GraphicsChoice::Default),
        "zink" => Ok(GraphicsChoice::Zink),
        _ => Err("expected default or zink".to_string()),
    }
}

fn on_or_off(raw: &str) -> Result<bool, String> {
    match raw {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("expected on or off".to_string()),
    }
}

fn graphics_card(raw: &str) -> Result<GraphicsCard, String> {
    match raw {
        "default" => Ok(GraphicsCard::Automatic),
        "fast" => Ok(GraphicsCard::Fast),
        _ => Err("expected default or fast".to_string()),
    }
}

pub fn java(raw: &str) -> Result<JavaChoice> {
    let is_automatic = |raw| matches!(raw, "auto" | "automatic");
    if is_automatic(raw) {
        return Ok(JavaChoice::default());
    }
    let (vendor, major) = match raw.split_once('-') {
        Some((id, major)) => {
            let vendor = JavaVendor::ALL.into_iter().find(|vendor| vendor.id() == id);
            (vendor, major)
        }
        None => (Some(JavaVendor::default()), raw),
    };
    if vendor.is_some() && is_automatic(major) {
        return Ok(JavaChoice::Automatic { vendor });
    }
    let is_version =
        major.starts_with(|c: char| c.is_ascii_digit()) && !major.contains(std::path::is_separator);
    if is_version && let Some((vendor, number)) = vendor.zip(major_of(major)) {
        return Ok(JavaChoice::Managed {
            vendor,
            major: number,
            // A number alone follows the newest.
            version: major.parse::<u32>().is_err().then(|| major.to_string()),
        });
    }
    // The game starts in another folder than this command.
    let path = std::path::absolute(raw)?;
    if !path.exists() {
        bail!("there is no Java at {}", path.display());
    }
    let path = Path::to_str(&path).ok_or_else(|| anyhow!("the path isn't Unicode"))?;
    Ok(JavaChoice::Path {
        path: path.to_string(),
    })
}

impl Choices {
    /// Changes `options`, which follow `defaults`, to what was chosen.
    pub fn make(&self, options: &mut InstanceOptions, defaults: &InstanceOptions) -> Result<()> {
        for name in &self.unset {
            match name {
                Named::Java => options.java = None,
                Named::MinMemory => options.min_memory = None,
                Named::MaxMemory => options.max_memory = None,
                Named::JvmArgs => options.jvm_args = None,
                Named::GameArgs => options.game_args = None,
                Named::Env => options.env = None,
                Named::Wrapper => options.wrapper = None,
                Named::PreLaunch => options.pre_launch = None,
                Named::PostExit => options.post_exit = None,
                Named::Window => options.window = None,
                Named::QuickPlay => options.quick_play = None,
                Named::Graphics => options.graphics = None,
                Named::GraphicsCard => options.graphics_card = None,
                Named::BackUpWorlds => options.back_up_worlds = None,
            }
        }
        if let Some(raw) = &self.java {
            options.java = Some(java(raw)?);
        }
        for variable in &self.env {
            let (name, value) = match variable.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (variable.as_str(), None),
            };
            // Its own ones take the place of the settings', so it gets those too.
            let env = options.env.get_or_insert_with(|| {
                let env = defaults.env.as_ref();
                env.cloned().unwrap_or_default()
            });
            env.retain(|variable| variable.name != name);
            env.extend(value.map(|value| EnvVar {
                name: name.to_string(),
                value: value.to_string(),
            }));
        }
        let quick_play = match (&self.world, &self.server) {
            (Some(folder), _) => Some(QuickPlay::World {
                folder: folder.clone(),
            }),
            (None, Some(address)) => Some(QuickPlay::Server {
                address: address.clone(),
            }),
            (None, None) => None,
        };
        fn choose<T: Clone>(option: &mut Option<T>, chosen: &Option<T>) {
            if chosen.is_some() {
                option.clone_from(chosen);
            }
        }
        choose(&mut options.min_memory, &self.min_memory);
        choose(&mut options.max_memory, &self.max_memory);
        choose(&mut options.jvm_args, &self.jvm_args);
        choose(&mut options.game_args, &self.game_args);
        choose(&mut options.wrapper, &self.wrapper);
        choose(&mut options.pre_launch, &self.pre_launch);
        choose(&mut options.post_exit, &self.post_exit);
        choose(&mut options.window, &self.window);
        choose(&mut options.quick_play, &quick_play);
        choose(&mut options.graphics, &self.graphics);
        choose(&mut options.graphics_card, &self.graphics_card);
        choose(&mut options.back_up_worlds, &self.back_up_worlds);
        options.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_java_is_named_by_its_vendor_and_version() {
        let managed = |vendor, major| JavaChoice::Managed {
            vendor,
            major,
            version: None,
        };
        assert_eq!(java("21").unwrap(), managed(JavaVendor::Temurin, 21));
        for vendor in JavaVendor::ALL {
            let raw = format!("{}-17", vendor.id());
            assert_eq!(java(&raw).unwrap(), managed(vendor, 17));
            let vendor = Some(vendor);
            let raw = raw.replace("17", "auto");
            assert_eq!(java(&raw).unwrap(), JavaChoice::Automatic { vendor });
        }
        for (raw, vendor, major, version) in [
            ("21.0.5", JavaVendor::Temurin, 21, "21.0.5"),
            ("temurin-8u442-b06", JavaVendor::Temurin, 8, "8u442-b06"),
            ("zulu-17.0.9", JavaVendor::Zulu, 17, "17.0.9"),
        ] {
            let version = Some(version.to_string());
            let release = JavaChoice::Managed {
                vendor,
                major,
                version,
            };
            assert_eq!(java(raw).unwrap(), release);
        }
        assert_eq!(java("auto").unwrap(), JavaChoice::default());
        for raw in ["oracle-21", "oracle-auto", "zulu", "zulu-x"] {
            assert!(java(raw).is_err(), "{raw}");
        }
    }
}
