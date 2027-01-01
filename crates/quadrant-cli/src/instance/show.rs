//! An instance in words and as JSON.

use std::path::Path;

use quadrant_core::{
    account::minecraft::xbox::Profile,
    launcher::{
        instance::{Instance, LoaderVersion},
        worlds::lost_with,
    },
    models::{GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, LogLine, QuickPlay},
};
use quadrant_host::launcher::{InstanceInfo, InstanceState};
use serde_json::{Value, json};

use crate::look::{facts, table};
use crate::output::date;

/// The instance's file, with what isn't in it.
pub fn json(info: &InstanceInfo) -> Value {
    let mut value = json!(info.instance);
    value["id"] = json!(info.instance.id());
    value["modpack"] = json!(info.modpack);
    value["modpackMadeFor"] = json!(info.made_for);
    let stray = info.stray_mods.as_ref();
    value["strayMods"] = json!(stray.map(|stray| &stray.target));
    value["state"] = json!(info.state);
    value
}

pub fn list(infos: &[InstanceInfo]) -> String {
    if infos.is_empty() {
        return "No instances yet; `quadrantmc instance create` makes one.".to_string();
    }
    let rows: Vec<_> = infos
        .iter()
        .map(|info| {
            [
                info.instance.id().to_string(),
                info.instance.name.clone(),
                info.instance.minecraft_version.clone(),
                loader(&info.instance),
                match &info.modpack {
                    Some(modpack) => format!("-> {modpack}"),
                    None => String::new(),
                },
                match info.state {
                    InstanceState::Idle => String::new(),
                    _ => state(&info.state),
                },
            ]
        })
        .collect();
    table(
        ["ID", "Name", "Minecraft", "Loader", "Modpack", "State"],
        &rows,
    )
}

fn loader(instance: &Instance) -> String {
    let Some(loader) = &instance.loader else {
        return "no loader".to_string();
    };
    let version = match &loader.version {
        LoaderVersion::Latest => "latest",
        LoaderVersion::Recommended => "recommended",
        LoaderVersion::Exact { version } => version,
    };
    format!("{} {version}", loader.kind)
}

fn state(state: &InstanceState) -> String {
    match state {
        InstanceState::Idle => "not running".to_string(),
        InstanceState::Installing { .. } => "being installed".to_string(),
        InstanceState::Running { game } => format!("running since {}", date(game.started)),
    }
}

/// A line of a game's log. Tabs would be lost, and with them which lines of a
/// stack trace belong together.
pub fn indented(line: &LogLine) -> String {
    line.text.replace('\t', "    ")
}

pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// `players` are those that this computer knows by name.
pub fn one(info: &InstanceInfo, folder: &Path, players: &[Profile]) -> String {
    let instance = &info.instance;
    let options = &instance.options;
    let mut rows = vec![
        ["name", &instance.name].map(str::to_string),
        ["id", instance.id()].map(str::to_string),
        ["minecraft", &instance.minecraft_version].map(str::to_string),
        ["loader".to_string(), loader(instance)],
        ["modpack".to_string(), modpack(info)],
        ["folder".to_string(), folder.display().to_string()],
        ["state".to_string(), state(&info.state)],
        ["played".to_string(), duration(instance.seconds_played)],
    ];
    if !instance.bound_modpacks().is_empty() {
        let bound = instance.bound_modpacks().join(", ");
        rows.push(["always plays".to_string(), bound]);
    }
    if let Some(at) = instance.last_played {
        rows.push(["last played".to_string(), date(at)]);
    }
    let mut chosen = |name: &str, value: Option<String>| {
        rows.extend(value.map(|value| [name.to_string(), value]));
    };
    chosen(
        "account",
        instance.account.map(|account| {
            let known = players.iter().find(|player| player.uuid == account);
            known.map_or_else(|| account.to_string(), |player| player.name.clone())
        }),
    );
    let megabytes = |memory: Option<u64>| memory.map(|memory| format!("{memory} MB"));
    chosen("java", options.java.as_ref().map(java));
    chosen("min memory", megabytes(options.min_memory));
    chosen("max memory", megabytes(options.max_memory));
    chosen("jvm args", options.jvm_args.clone());
    chosen("game args", options.game_args.clone());
    for variable in options.env.iter().flatten() {
        chosen("env", Some(format!("{}={}", variable.name, variable.value)));
    }
    chosen("wrapper", options.wrapper.clone());
    chosen("pre-launch", options.pre_launch.clone());
    chosen("post-exit", options.post_exit.clone());
    chosen("window", options.window.map(window));
    chosen("opens", options.quick_play.as_ref().map(quick_play));
    chosen("graphics", options.graphics.map(graphics));
    chosen("graphics card", options.graphics_card.map(graphics_card));
    let on_or_off = |on| if on { "on" } else { "off" }.to_string();
    chosen("world backups", options.back_up_worlds.map(on_or_off));
    facts(&rows)
}

fn modpack(info: &InstanceInfo) -> String {
    match (&info.modpack, &info.made_for, &info.stray_mods) {
        (Some(modpack), Some(game), _) => format!("{modpack}, which is made for {game}"),
        (Some(modpack), None, _) => modpack.clone(),
        (None, _, Some(stray)) if stray.is_there => {
            format!("none, its mods are in {}", stray.target.display())
        }
        (None, _, Some(stray)) => {
            format!("gone, it was in {}", stray.target.display())
        }
        (None, _, None) => "none, its own mods".to_string(),
    }
}

fn java(java: &JavaChoice) -> String {
    match java {
        JavaChoice::Automatic { vendor: None } => "automatic".to_string(),
        JavaChoice::Automatic {
            vendor: Some(vendor),
        } => format!("{}-auto", vendor.id()),
        JavaChoice::Managed {
            vendor,
            major,
            version,
        } => match version {
            Some(version) => format!("{}-{version}", vendor.id()),
            None => format!("{}-{major}", vendor.id()),
        },
        JavaChoice::Path { path } => path.clone(),
    }
}

fn window(window: GameWindow) -> String {
    match window {
        GameWindow::Default => "default".to_string(),
        GameWindow::Fullscreen => "fullscreen".to_string(),
        GameWindow::Size { width, height } => format!("{width}x{height}"),
    }
}

fn quick_play(quick_play: &QuickPlay) -> String {
    match quick_play {
        QuickPlay::World { folder } => format!("the world {folder}"),
        QuickPlay::Server { address } => format!("the server {address}"),
    }
}

fn graphics(graphics: GraphicsChoice) -> String {
    match graphics {
        GraphicsChoice::Default => "default".to_string(),
        GraphicsChoice::Zink => "zink".to_string(),
    }
}

fn graphics_card(card: GraphicsCard) -> String {
    match card {
        GraphicsCard::Automatic => "default".to_string(),
        GraphicsCard::Fast => "fast".to_string(),
    }
}

/// What is lost with an instance, its worlds by name.
pub fn losses(folder: &Path) -> String {
    let Ok(worlds) = lost_with(folder) else {
        return "Its worlds, if it has any (Quadrant can't look for them), settings, and its own mods and packs".to_string();
    };
    match worlds.as_slice() {
        [] => "Its settings and its own mods and packs".to_string(),
        worlds => format!(
            "Its worlds ({}), settings, and its own mods and packs",
            worlds.join(", ")
        ),
    }
}
