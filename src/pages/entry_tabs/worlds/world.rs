//! The worlds of the list, and what is done to one.

use gpui::{
    App, Context, Div, InteractiveElement as _, ObjectFit, ParentElement as _, PathPromptOptions,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex};
use quadrant_core::{
    error::ErrorCode,
    launcher::{
        destinations::OPENS_WORLDS,
        manifest::is_older,
        worlds::{Difficulty, GameMode, World, world_path},
    },
    models::QuickPlay,
};
use quadrant_host::launcher::PlayOptions;

use super::{
    Worlds, dialogs,
    op::{Act, Op},
};
use crate::{
    assets::MdIcon,
    i18n::t,
    instances::{self, play},
    local_images::{Filling, Source},
    ops::InFlight,
    pages::{
        dialog_choice,
        entry_tabs::{dates, ui},
        installed_content::format_size,
    },
    theme::{self, Tone},
    widgets::{self, Button},
};

fn mode_key(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "modeSurvival",
        GameMode::Creative => "modeCreative",
        GameMode::Adventure => "modeAdventure",
        GameMode::Spectator => "modeSpectator",
    }
}

fn difficulty_key(difficulty: Difficulty) -> &'static str {
    match difficulty {
        Difficulty::Peaceful => "difficultyPeaceful",
        Difficulty::Easy => "difficultyEasy",
        Difficulty::Normal => "difficultyNormal",
        Difficulty::Hard => "difficultyHard",
    }
}

/// "Survival · Hard · Played today · 412MB", with the Minecraft version it was
/// saved with where that isn't the game's, `version`.
pub fn facts(world: &World, version: &str) -> String {
    if !world.is_readable {
        return t("errorWorldUnreadable").to_string();
    }
    let mut facts = Vec::new();
    if world.hardcore {
        facts.push(t("modeHardcore"));
    } else {
        facts.extend(world.mode.map(|mode| t(mode_key(mode))));
        // Nothing is hard for a builder.
        let hard = world
            .difficulty
            .filter(|_| world.mode != Some(GameMode::Creative));
        facts.extend(hard.map(|difficulty| t(difficulty_key(difficulty))));
    }
    let other = world.version.as_deref().filter(|other| *other != version);
    facts.extend(other.map(|other| format!("Minecraft {other}").into()));
    facts.extend(world.last_played.map(dates::played));
    facts.push(format_size(world.size).into());
    facts.join(" · ")
}

/// The button that starts the game straight into something, with the modpack
/// `pack` if the page is that one's: the instance can have another one's mods.
pub(super) fn play_into(
    selector: String,
    label: SharedString,
    into: QuickPlay,
    (id, pack): (&str, Option<&str>),
    can_play: bool,
    cx: &mut App,
) -> Button {
    let (id, pack) = (id.to_string(), pack.map(str::to_string));
    let how = PlayOptions {
        straight_into: Some(into),
        ..PlayOptions::default()
    };
    let starts = InFlight::<instances::Op>::is_any(cx, |op| {
        matches!(op, instances::Op::Play { id: other, how: other_how }
            if *other == id && other_how.straight_into == how.straight_into)
    });
    widgets::wide_button(
        SharedString::from(selector.clone()),
        Tone::Control,
        label,
        MdIcon::PlayArrow,
        cx,
    )
    .debug_selector(move || selector)
    .loading(starts)
    .map(widgets::disabled_when(!can_play && !starts))
    .on_click(move |_, window, cx| {
        let (id, how) = (id.clone(), how.clone());
        match pack.clone() {
            Some(pack) => play::play_modpack(pack, Some(id), how, window, cx),
            None => play::play_with(id, how, window, cx),
        }
    })
}

/// The wide picture of a world.
pub(super) fn picture(
    world: &World,
    pictures: &gpui::Entity<crate::local_images::LocalImages>,
    cx: &mut App,
) -> Div {
    let image = world.icon.as_ref().and_then(|icon| {
        let source = Source::File(icon.clone());
        pictures.update(cx, |pictures, cx| pictures.get(&source, cx))
    });
    tile(MdIcon::WbSunny).w(rems(4.25)).child(Filling {
        id: format!("world-picture-{}", world.folder).into(),
        image,
        corners: theme::radius_tile().into(),
        fit: ObjectFit::Cover,
    })
}

/// The box of a row's picture, with an icon until that is there.
pub(super) fn tile(icon: MdIcon) -> Div {
    let p = theme::palette();
    h_flex()
        .relative()
        .flex_none()
        .size_12()
        .justify_center()
        .rounded(theme::radius_tile())
        .bg(p.control)
        .text_color(p.text_muted)
        .child(Icon::new(icon).size_6())
}

impl Worlds {
    pub(super) fn render_worlds_head(&self, cx: &mut Context<Self>) -> Div {
        let imports = InFlight::<Op>::is_any(cx, |op| {
            op.of == self.id && matches!(op.act, Act::Import(_))
        });
        let busy = self.is_busy(cx);
        let import = widgets::wide_button(
            "import-world",
            Tone::Control,
            t("importWorld"),
            MdIcon::Add,
            cx,
        )
        .debug_selector(|| "import-world".into())
        .loading(imports)
        .map(widgets::disabled_when(busy && !imports));
        let (id, view) = (self.id.clone(), cx.weak_entity());
        let import = import.with_menu(move |menu, _, _| {
            let (zip, folder) = (id.clone(), id.clone());
            let view = view.clone();
            menu.item(ui::entry(
                "import-zip",
                t("importWorldZip"),
                None,
                MdIcon::Archive,
                move |_, cx| import_world(zip.clone(), false, cx),
            ))
            .item(ui::entry(
                "import-folder",
                t("importWorldFolder"),
                None,
                MdIcon::Folder,
                move |_, cx| import_world(folder.clone(), true, cx),
            ))
            .item(ui::entry(
                "import-backup",
                t("importWorldBackup"),
                None,
                MdIcon::History,
                move |window, cx| {
                    let _ = view.update(cx, |this, cx| this.open_backups(None, window, cx));
                },
            ))
        });
        let runs = ui::is_running(&self.id, cx).then(|| {
            ui::nothing(t("worldsWhileRunning"))
                .debug_selector(|| "worlds-running".into())
                .pt_0()
        });
        div()
            .w_full()
            .child(ui::head(t("worlds"), [import]))
            .children(runs)
    }

    pub(super) fn render_world(&self, world: World, cx: &mut Context<Self>) -> Div {
        let instance = self.instances.read(cx).get(&self.id);
        let version = instance.map(|info| info.instance.minecraft_version.clone());
        let version = version.unwrap_or_default();
        let busy = self.is_busy(cx);
        let folder = world.folder.clone();
        let into = QuickPlay::World {
            folder: folder.clone(),
        };
        let can_play = !busy && world.is_readable;
        let play = play_into(
            format!("play-world-{folder}"),
            t("play"),
            into,
            (&self.id, self.pack.as_deref()),
            can_play,
            cx,
        )
        .when(is_older(&version, OPENS_WORLDS), |play| {
            play.tooltip(t("quickPlayWorldHint"))
        });
        let works =
            InFlight::<Op>::is_any(cx, |op| op.of == self.id && op.act.world() == Some(&folder));
        let more = ui::menu_button(
            SharedString::from(format!("more-world-{folder}")),
            Tone::Control,
            Some(&world.name),
            works,
            cx,
        )
        .debug_selector({
            let folder = folder.clone();
            move || format!("more-world-{folder}")
        });
        let (view, id, of_menu) = (cx.weak_entity(), self.id.clone(), world.clone());
        let more = more.with_menu(move |menu, _, _| {
            let world = of_menu.clone();
            let act = |press: fn(String, &World, &mut Window, &mut App)| {
                let (id, world) = (id.clone(), world.clone());
                move |window: &mut Window, cx: &mut App| press(id.clone(), &world, window, cx)
            };
            let readable = world.is_readable;
            let (packs, opened) = (view.clone(), world.clone());
            let (backups, kept) = (view.clone(), world.clone());
            menu.item(
                ui::entry(
                    "world-back-up",
                    t("backUpWorld"),
                    Some(t("backUpWorldHint")),
                    MdIcon::Archive,
                    act(back_up),
                )
                .disabled(busy),
            )
            .item(ui::entry(
                "world-backups",
                t("backups"),
                None,
                MdIcon::History,
                move |window, cx| {
                    let world = Some(kept.clone());
                    let _ = backups.update(cx, |this, cx| this.open_backups(world, window, cx));
                },
            ))
            .item(
                ui::entry(
                    "world-copy",
                    t("copyEllipsis"),
                    Some(t("copyWorldHint")),
                    MdIcon::ContentCopy,
                    act(|of, world, window, cx| drop(dialogs::copy_world(of, world, window, cx))),
                )
                .disabled(busy || !readable),
            )
            .item(
                ui::entry(
                    "world-rename",
                    t("renameEllipsis"),
                    None,
                    MdIcon::Edit,
                    act(dialogs::rename_world),
                )
                .disabled(busy || !readable),
            )
            .item(ui::entry(
                "world-packs",
                t("dataPacks"),
                None,
                MdIcon::Extension,
                move |window, cx| {
                    let world = opened.clone();
                    let _ = packs.update(cx, |this, cx| this.open_packs(world, window, cx));
                },
            ))
            .item(ui::entry(
                "world-folder",
                t("openGameFolder"),
                None,
                MdIcon::Folder,
                act(open_folder),
            ))
            .separator()
            .item(ui::danger_entry_unless(
                busy,
                "world-delete",
                "deleteMenu",
                act(dialogs::delete_world),
            ))
        });
        ui::row(format!("world-{folder}"))
            .child(picture(&world, &self.pictures, cx))
            .child(ui::about(
                world.name.clone().into(),
                ui::line(facts(&world, &version)),
            ))
            .child(h_flex().flex_none().gap_2().child(play).child(more))
    }
}

fn back_up(of: String, world: &World, _: &mut Window, cx: &mut App) {
    let act = Act::BackUp {
        world: world.folder.clone(),
        called: world.name.clone(),
    };
    InFlight::start(Op { of, act }, cx);
}

fn open_folder(of: String, world: &World, _: &mut Window, cx: &mut App) {
    let folder = world.folder.clone();
    ui::open_folder(of, move |game| world_path(&game, &folder), cx);
}

/// Asks for a zip or a folder with worlds, and brings them into the game.
fn import_world(of: String, folder: bool, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: !folder,
        directories: folder,
        multiple: false,
        prompt: Some(t("importWorldTitle")),
    });
    cx.spawn(async move |cx| {
        let chosen = dialog_choice(chosen.await);
        cx.update(|cx| match chosen {
            Ok(paths) => {
                if let Some(from) = paths.into_iter().flatten().next() {
                    let act = Act::Import(from);
                    // The game can have been started while it was chosen.
                    if !InFlight::start(Op { of, act }, cx) {
                        instances::fail(ErrorCode::Busy.into(), cx);
                    }
                }
            }
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}
