//! What a button can do about a crash.

use gpui::{
    App, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::{
    launcher::{
        crash::{Cause, CauseKind, Explanation, NextStep},
        instance::{InstanceLoader, LoaderVersion},
        options::InstanceOptions,
        platform::{suggested_memory, total_memory},
        repair::{Game, Lack, Repair},
    },
    links::ModLink,
    models::{JavaChoice, JavaVendor},
    modpacks::{items::PackItem, needs::RelatedMod},
};
use quadrant_host::{QuadrantHost, launcher::InstanceInfo};

use super::{
    CrashId, Crashes, Found,
    op::{Done, Jar, Op, Way},
};
use crate::{
    app,
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_count, t_with},
    instances::{self, Change, Group, Instances, mismatch},
    ops::InFlight,
};

/// In MB: how fine memory is given, and what the game needs at the least.
const MEMORY_STEP: u64 = 512;
const LEAST_MEMORY: u64 = 2048;

#[derive(Clone, PartialEq, Debug)]
pub enum Fix {
    /// The instance runs with this one from now on.
    Java(JavaChoice),
    NewestLoader(InstanceLoader),
    /// The instance becomes what its modpack is made for.
    PackGame,
    /// It gets at most this much, in MB.
    Memory(u64),
    /// Looks for the mod, to install it into the modpack.
    FindMod {
        pack: String,
        name: String,
    },
    /// Opens the mod's page, where another version of it can be installed.
    OtherVersion {
        pack: String,
        name: String,
        link: ModLink,
    },
    /// Gets a mod right.
    Repair(ModRepair),
    /// The same for several of a modpack.
    RepairAll(Vec<ModRepair>),
    TurnOff {
        jar: Jar,
        name: String,
    },
    Delete {
        jar: Jar,
        name: String,
    },
    /// Quadrant switches only the mods of a modpack. Without one the user has
    /// to take the jar out.
    ModsFolder,
}

/// A mod of a modpack that is missing or needs another version.
#[derive(Clone, PartialEq, Debug)]
pub struct ModRepair {
    pub pack: String,
    pub name: String,
    /// The game it is for.
    pub game: Game,
    pub repair: Repair,
    /// Its page, for one that is there.
    pub link: Option<ModLink>,
}

impl ModRepair {
    pub fn key(&self) -> (String, Repair) {
        (self.pack.clone(), self.repair.clone())
    }

    /// The jar that is there now.
    pub fn jar(&self) -> Option<Jar> {
        match &self.repair {
            Repair::Change { file } => Some(Jar {
                pack: self.pack.clone(),
                file: file.clone(),
            }),
            Repair::Install { .. } => None,
        }
    }

    /// What the user can do when there is no version to take: be without the
    /// mod, for good or until it has one, or look for themselves. `briefly`
    /// where others need room too.
    pub fn instead(&self, lack: Lack, briefly: bool) -> Vec<Fix> {
        let (pack, name) = (self.pack.clone(), self.name.clone());
        let Some(jar) = self.jar() else {
            return vec![Fix::FindMod { pack, name }];
        };
        let turn_off = Fix::TurnOff {
            jar: jar.clone(),
            name: name.clone(),
        };
        let link = self.link.clone();
        let other = link.map(|link| Fix::OtherVersion {
            pack,
            name: name.clone(),
            link,
        });
        if lack == Lack::Barred {
            // It is on the mod's page.
            return other.into_iter().chain([turn_off]).collect();
        }
        if briefly {
            return vec![turn_off];
        }
        let delete = Fix::Delete { jar, name };
        [turn_off, delete].into_iter().chain(other).collect()
    }
}

/// Has the host read the crash, with what can be done about it now.
pub async fn find(host: QuadrantHost, id: CrashId) -> anyhow::Result<Found> {
    let launcher = host.launcher();
    let explanation = launcher.explain_crash(&id.instance, &id.run).await?;
    let info = launcher.get(&id.instance)?;
    let defaults = InstanceOptions::defaults(&host.config_values()?);
    let options = info.instance.options.clone().or(&defaults);
    let can = Can {
        info: &info,
        vendor: options.java.and_then(|java| java.vendor()),
        max_memory: options
            .max_memory
            .unwrap_or_else(|| suggested_memory(total_memory())),
        total_memory: total_memory(),
        // Of a modpack that can't be read, no mod is known.
        listed: |file: &str| {
            let entry = host.mod_in_file(info.modpack.as_deref()?, file).ok()??;
            let link = entry.source.site().map(|_| ModLink {
                source: entry.source.clone(),
                id: entry.id,
                file_id: None,
            });
            Some((entry.name, link)).filter(|(name, _)| !name.is_empty())
        },
    };
    let fixes = can.fix(&explanation);
    Ok(Found { explanation, fixes })
}

/// What there is to change.
struct Can<'a, F> {
    info: &'a InstanceInfo,
    /// Whose Java it has now.
    vendor: Option<JavaVendor>,
    /// In MB, as the game has it now.
    max_memory: u64,
    total_memory: Option<u64>,
    /// The name of the mod that the modpack lists with this jar, and where it
    /// is from.
    listed: F,
}

impl<F: Fn(&str) -> Option<(String, Option<ModLink>)>> Can<'_, F> {
    fn fix(&self, crash: &Explanation) -> Vec<Fix> {
        let mut fixes = self.fix_all(crash);
        // The mods are for another game than this, which no other version of
        // theirs for the modpack's own would change.
        if self.info.made_for.is_some() && fixes.iter().any(|fix| fix.repair().is_some()) {
            fixes.retain(|fix| fix.repair().is_none());
            fixes.insert(0, Fix::PackGame);
        }
        fixes
    }

    fn fix_all(&self, crash: &Explanation) -> Vec<Fix> {
        let mut fixes = Vec::new();
        for cause in &crash.causes {
            fixes.extend(self.fix_cause(cause, crash));
        }
        if crash.causes.is_empty() {
            let files = crash.suspects.iter().filter_map(|suspect| {
                let file = suspect.file.as_deref()?;
                Some((file, suspect.name.as_str()))
            });
            for (nth, (file, name)) in files.enumerate() {
                // Only the likeliest gets another version, since it may be
                // none of them.
                if nth == 0 {
                    fixes.extend(self.change(file, name).filter(|fix| fix.repair().is_some()));
                }
                fixes.extend(self.without(file, Some(name)));
            }
        }
        fixes
    }

    /// Another version of the mod that has this jar, which the crash calls
    /// `name`.
    fn change(&self, file: &str, name: &str) -> Option<Fix> {
        let pack = self.info.modpack.clone()?;
        let (_, link) = (self.listed)(file)?;
        let name = name.to_string();
        Some(match link {
            Some(_) => Fix::Repair(ModRepair {
                pack,
                name,
                game: self.game(),
                repair: Repair::Change {
                    file: file.to_string(),
                },
                link,
            }),
            None => Fix::FindMod { pack, name },
        })
    }

    fn game(&self) -> Game {
        let instance = &self.info.instance;
        Game {
            minecraft: instance.minecraft_version.clone(),
            loader: instance.loader.as_ref().map(|loader| loader.kind),
        }
    }

    /// What helps mods that aren't for the game's version.
    fn fix_for_game(&self, needed_by: &[String], crash: &Explanation) -> Vec<Fix> {
        let files = needed_by.iter().filter_map(|id| {
            let file = crash.files.get(id)?;
            Some((file, crash.name_of(id)))
        });
        let files: Vec<_> = files.collect();
        let change = |(file, name): &(&String, &str)| {
            let change = self.change(file, name);
            change.or_else(|| self.without(file, Some(name)))
        };
        let mut fixes: Vec<_> = files.iter().filter_map(change).collect();
        if let [(file, name)] = files.as_slice() {
            fixes.extend(self.without(file, Some(name)));
        }
        fixes
    }

    fn fix_cause(&self, cause: &Cause, crash: &Explanation) -> Vec<Fix> {
        let pack = self.info.modpack.clone();
        let find = |name: &str| {
            pack.clone().map(|pack| Fix::FindMod {
                pack,
                name: name.to_string(),
            })
        };
        let fix = match (&cause.next_step, &cause.kind) {
            (NextStep::ChangeJava { major }, _) => Some(Fix::Java(match *major {
                Some(major) => JavaChoice::Managed {
                    vendor: self.vendor.unwrap_or_default(),
                    major,
                    version: None,
                },
                None => JavaChoice::Automatic {
                    vendor: self.vendor,
                },
            })),
            (NextStep::InstallMod { id }, kind) => pack.clone().map(|pack| {
                let name = match kind {
                    CauseKind::MissingMod { name, .. } => name,
                    _ => id,
                };
                Fix::Repair(ModRepair {
                    pack,
                    name: name.clone(),
                    game: self.game(),
                    repair: Repair::Install { id: id.clone() },
                    link: None,
                })
            }),
            (NextStep::ChangeModVersion { .. }, CauseKind::WrongVersion { id, needed_by, .. })
                if id == "minecraft" =>
            {
                return self.fix_for_game(needed_by, crash);
            }
            (NextStep::ChangeModVersion { id, file }, kind) => {
                // Forge's log only has ids.
                let name = match kind {
                    CauseKind::WrongVersion { name, .. } if name != id => name,
                    _ => crash.name_of(id),
                };
                let file = file.as_deref();
                let change = file.and_then(|file| self.change(file, name));
                change.or_else(|| find(name))
            }
            (NextStep::ChangeLoaderVersion, _) => {
                let loader = self.info.instance.loader.as_ref();
                // The newest is all that Quadrant can offer.
                let loader = loader.filter(|loader| loader.version != LoaderVersion::Latest);
                loader.map(|loader| {
                    Fix::NewestLoader(InstanceLoader {
                        kind: loader.kind,
                        version: LoaderVersion::Latest,
                    })
                })
            }
            (NextStep::TurnOffOne { files }, kind) => {
                // Two of the same name are told apart by their files.
                let is_twice = matches!(kind, CauseKind::DuplicateMod { .. });
                let name = |file| is_twice.then_some(file);
                let off = files.iter().map(String::as_str);
                return off
                    .filter_map(|file| self.without(file, name(file)))
                    .collect();
            }
            (NextStep::MoreMemory, _) => more_memory(self.max_memory, self.total_memory),
            (NextStep::LessMemory, _) => less_memory(self.max_memory),
            // Where a driver is from is different on every computer.
            (NextStep::UpdateGraphicsDriver, _) => None,
        };
        Vec::from_iter(fix)
    }

    fn without(&self, file: &str, name: Option<&str>) -> Option<Fix> {
        let Some(pack) = self.info.modpack.clone() else {
            return Some(Fix::ModsFolder);
        };
        let name = match name {
            Some(name) => name.to_string(),
            None => match (self.listed)(file) {
                Some((name, _)) => name,
                None => file.to_string(),
            },
        };
        let file = file.to_string();
        let jar = Jar { pack, file };
        Some(Fix::TurnOff { jar, name })
    }
}

/// Half as much again, as long as the computer keeps enough for itself.
fn more_memory(now: u64, total: Option<u64>) -> Option<Fix> {
    let most = total?.saturating_sub(LEAST_MEMORY) / MEMORY_STEP * MEMORY_STEP;
    let more = (now + now / 2).div_ceil(MEMORY_STEP) * MEMORY_STEP;
    let more = more.min(most);
    (more > now).then_some(Fix::Memory(more))
}

fn less_memory(now: u64) -> Option<Fix> {
    let less = (now * 3 / 4 / MEMORY_STEP * MEMORY_STEP).max(LEAST_MEMORY);
    (less < now).then_some(Fix::Memory(less))
}

/// "6 GB", "4.5 GB"
fn amount(megabytes: u64) -> String {
    format!("{} GB", megabytes as f64 / 1024.)
}

impl Fix {
    pub fn repair(&self) -> Option<&ModRepair> {
        match self {
            Self::Repair(repair) => Some(repair),
            _ => None,
        }
    }

    /// The jar that it does something to.
    pub fn jar(&self) -> Option<&Jar> {
        match self {
            Self::TurnOff { jar, .. } | Self::Delete { jar, .. } => Some(jar),
            _ => None,
        }
    }

    /// The modpack whose files it changes.
    pub fn pack(&self) -> Option<&str> {
        match self {
            Self::Repair(repair) => Some(&repair.pack),
            Self::RepairAll(repairs) => repairs.first().map(|repair| &*repair.pack),
            fix => fix.jar().map(|jar| &*jar.pack),
        }
    }

    pub fn label(&self) -> SharedString {
        match self {
            Self::Java(JavaChoice::Managed { major, .. }) => {
                t_with("crashUseJava", &[("java", &major.to_string())])
            }
            Self::Java(_) => t("useRightJava"),
            Self::NewestLoader(loader) => {
                t_with("crashNewestLoader", &[("loader", &loader.kind.to_string())])
            }
            Self::PackGame => t("modpackTakeGame"),
            Self::Memory(most) => t_with("crashSetMemory", &[("amount", &amount(*most))]),
            Self::FindMod { name, .. } => t_with("crashFindMod", &[("name", name)]),
            Self::OtherVersion { name, .. } => t_with("crashOtherVersion", &[("name", name)]),
            Self::Repair(ModRepair { name, repair, .. }) => match repair {
                Repair::Install { .. } => t_with("crashInstall", &[("name", name)]),
                Repair::Change { .. } => t_with("crashChangeVersion", &[("name", name)]),
            },
            Self::RepairAll(repairs) => t_count("crashRepairAll", repairs.len(), &[]),
            Self::TurnOff { name, .. } => t_with("crashTurnOff", &[("name", name)]),
            Self::Delete { name, .. } => t_with("crashDelete", &[("name", name)]),
            Self::ModsFolder => t("crashModsFolder"),
        }
    }

    /// Whether the instance has it that way already.
    pub fn is_made(&self, info: &InstanceInfo) -> bool {
        let instance = &info.instance;
        match self {
            Self::Java(java) => instance.options.java.as_ref() == Some(java),
            Self::NewestLoader(loader) => instance.loader.as_ref() == Some(loader),
            Self::PackGame => info.made_for.is_none(),
            Self::Memory(most) => instance.options.max_memory == Some(*most),
            _ => false,
        }
    }

    pub fn press(&self, info: &InstanceInfo, window: &mut Window, cx: &mut App) {
        let instance = &info.instance;
        let change = match self {
            Self::Java(java) => {
                let options = InstanceOptions {
                    java: Some(java.clone()),
                    ..Default::default()
                };
                Change::Options(Group::Java, Box::new(options))
            }
            Self::Memory(most) => {
                let min = instance.options.min_memory;
                let options = InstanceOptions {
                    min_memory: min.map(|min| min.min(*most)),
                    max_memory: Some(*most),
                    ..Default::default()
                };
                Change::Options(Group::Memory, Box::new(options))
            }
            Self::PackGame => {
                let op = mismatch::take_game(info);
                let then = move |takes: bool, _: &mut Window, cx: &mut App| {
                    if takes {
                        Instances::change(op.clone(), cx);
                    }
                };
                return mismatch::ask_about(info, then, window, cx);
            }
            Self::NewestLoader(loader) => Change::Game {
                minecraft_version: instance.minecraft_version.clone(),
                loader: Some(loader.clone()),
            },
            Self::FindMod { pack, name } => {
                return app::find_mod(name.clone(), pack.clone(), window, cx);
            }
            Self::OtherVersion { pack, link, .. } => {
                return app::open_mod(link.clone(), pack.clone(), window, cx);
            }
            Self::Repair(repair) => return start_repairs(vec![repair.clone()], cx),
            Self::RepairAll(repairs) => return start_repairs(repairs.clone(), cx),
            Self::TurnOff { jar, name } => {
                return be_without(Way::Off, jar.clone(), name.clone(), None, window, cx);
            }
            Self::Delete { jar, name } => {
                return be_without(Way::Deleted, jar.clone(), name.clone(), None, window, cx);
            }
            Self::ModsFolder => return open_mods(instance.id().to_string(), cx),
        };
        let id = instance.id().to_string();
        Instances::change(instances::Op::Edit { id, change }, cx);
    }
}

fn start_repairs(repairs: Vec<ModRepair>, cx: &mut App) {
    let tried = Crashes::global(cx).read(cx).tried(&repairs);
    InFlight::start(Op::Repair { repairs, tried }, cx);
}

/// Takes the mod out of the game, after a question if others need it or if
/// that is for good.
fn be_without(
    way: Way,
    jar: Jar,
    name: String,
    with: Option<Vec<PackItem>>,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let op = Op::BeWithout {
        way,
        jar: jar.clone(),
        name: name.clone(),
        with,
    };
    let then = move |result: &Result<Done, SharedString>, cx: &mut App| {
        if let Ok(Done::ToAsk(others)) = result {
            let others = others.clone();
            let _ = handle.update(cx, |_, window, cx| ask(way, jar, name, others, window, cx));
        }
    };
    InFlight::start_then(op, then, cx);
}

/// Asks whether to go on, when the mods that need it are turned off too.
fn ask(
    way: Way,
    jar: Jar,
    name: String,
    others: Vec<RelatedMod>,
    window: &mut Window,
    cx: &mut App,
) {
    let ask = match way {
        Way::Off => Ask::new(
            t_with("crashTurnOffTitle", &[("name", &name)]),
            t_count("crashTurnOffAll", others.len() + 1, &[]),
        ),
        Way::Deleted => {
            Ask::destructive(t_with("crashDeleteTitle", &[("name", &name)]), t("delete"))
        }
    };
    let names: Vec<SharedString> = others.iter().map(|it| it.name.clone().into()).collect();
    let with = others.into_iter().map(|it| it.item).collect();
    let body = move |_: &mut Window, _: &mut App| {
        let list = (!names.is_empty()).then(|| {
            let names = names.iter().map(|name| gpui::div().child(name.clone()));
            v_flex()
                .id("turned-off-too")
                .debug_selector(|| "turned-off-too".into())
                .max_h(gpui::rems(14.))
                .overflow_y_scroll()
                .children(names)
        });
        v_flex()
            .gap_4()
            .children((way == Way::Deleted).then(|| t("crashDeleteText")))
            .children(list.is_some().then(|| t("crashTurnOffText")))
            .children(list)
    };
    let go =
        move |window: &mut Window, cx: &mut App| be_without(way, jar, name, Some(with), window, cx);
    ask.of_launcher().open(body, go, window, cx);
}

fn open_mods(id: String, cx: &mut App) {
    let folder = Backend::global(cx).run(cx, |host| async move {
        let folder = host.launcher().game_folder(&id)?;
        // The game makes it at its first start.
        Ok(Some(folder.join("mods"))
            .filter(|mods| mods.is_dir())
            .unwrap_or(folder))
    });
    cx.spawn(async move |cx| {
        let folder = folder.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_changed_within_what_the_computer_has() {
        let total = Some(16 * 1024);
        assert_eq!(more_memory(4096, total), Some(Fix::Memory(6144)));
        assert_eq!(more_memory(3000, total), Some(Fix::Memory(4608)));
        assert_eq!(more_memory(12 * 1024, total), Some(Fix::Memory(14 * 1024)));
        assert_eq!(more_memory(14 * 1024, total), None);
        assert_eq!(more_memory(4096, None), None);
        assert_eq!(less_memory(8192), Some(Fix::Memory(6144)));
        assert_eq!(less_memory(2048), None);
        assert_eq!(amount(4608), "4.5 GB");
        assert_eq!(amount(6144), "6 GB");
    }
}
