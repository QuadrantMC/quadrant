//! What the player of a connected account wears, and the skins kept on this
//! computer to change that to.
//!
//! The library is read from disk and is there without a network. What is worn
//! is asked of Minecraft, once as the page opens and after what the user does
//! about a failure. A change is an [`Op`], which answers with what is worn
//! after it. The skins that the user wants on every computer are kept with the
//! Quadrant ID ([`syncing`]).

mod op;
mod syncing;
#[cfg(test)]
mod tests;
mod view;

use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Context, EventEmitter, InteractiveElement as _, ParentElement as _,
    PathPromptOptions, SharedString, Styled as _, Task, Window, div,
};
use gpui_component::{WindowExt as _, v_flex};
use quadrant_core::account::minecraft::{
    ConnectionId, MinecraftError,
    skin_image::Side,
    skins::{Skin, SkinChange},
};
use quadrant_host::{
    QuadrantHost,
    minecraft::{Outfit, Wardrobe},
};

use super::{
    dialogs::{self, Whose, ready_if},
    known_words, op as account,
    picture::Picture,
};
use crate::{
    backend::Backend,
    dialog::Ask,
    i18n::{describe, t, t_with},
    loadable::Loadable,
    ops::{Ended, InFlight},
    pages::dialog_choice,
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
};
use op::{Did, Op, Outcome};
use syncing::Cloud;

/// How much larger a skin's pixels are drawn in the library, and of the one
/// that is looked at. Both are sharp on a screen with twice the pixels too.
const SMALL: u32 = 6;
const LARGE: u32 = 14;

/// The button back to the account was pressed.
pub struct Back;

/// A skin of the library.
struct Kept {
    skin: Skin,
    figure: Picture,
}

impl Kept {
    fn new(skin: Skin) -> Self {
        let figure = skin.image.figure(skin.model, Side::Front, None);
        Self {
            figure: Picture::new(&figure, SMALL),
            skin,
        }
    }
}

/// What Minecraft says the player wears.
enum Worn {
    Reading,
    /// Only the account's password can find out.
    Locked,
    Failed(SharedString),
    Known(Box<Wardrobe>),
}

/// The picked skin as it is looked at, from both sides.
struct Figures {
    skin: Skin,
    cape: Option<String>,
    front: Picture,
    back: Picture,
}

/// What putting on what is picked would do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    /// It is worn already, or nobody knows what is.
    Nothing,
    /// The skin, and the cape if another one is picked too.
    Skin,
    Cape,
    NoCape,
}

pub struct SkinsPage {
    id: ConnectionId,
    /// The player's.
    name: String,
    library: Loadable<Vec<Kept>>,
    listing: Task<()>,
    worn: Worn,
    asking: Task<()>,
    /// The file of the skin that was picked. Until then it is the worn one.
    picked: Option<String>,
    /// The cape that was picked, or none. Until then it is the worn one.
    cape: Option<Option<String>>,
    figures: Option<Figures>,
    cloud: Cloud,
    /// Why the last sync wasn't finished.
    sync_failed: Option<SharedString>,
}

impl EventEmitter<Back> for SkinsPage {}

impl SkinsPage {
    pub fn new(id: ConnectionId, name: String, cx: &mut Context<Self>) -> Self {
        let mut page = Self::unread(id, name, cx);
        page.refresh(cx);
        page.ask(cx);
        page
    }

    fn unread(id: ConnectionId, name: String, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |page: &mut Self, _, ended: &Ended<Op>, cx| {
            page.ended(&ended.op, &ended.result, cx)
        })
        .detach();
        // The button that unlocks shows it.
        InFlight::<account::Op>::follow(cx);
        cx.on_release(|page, cx| {
            page.show_library(Loadable::Idle, cx);
            page.show_figures(None, cx);
        })
        .detach();
        Self {
            id,
            name,
            library: Loadable::Loading,
            listing: Task::ready(()),
            worn: Worn::Reading,
            asking: Task::ready(()),
            picked: None,
            cape: None,
            figures: None,
            cloud: Cloud::Unknown,
            sync_failed: None,
        }
    }

    pub fn title(&self, cx: &App) -> SharedString {
        t_with("skinsOf", &[("name", &Prefs::hide(&self.name, cx))])
    }

    /// Shows made-up skins, of which `picked` is looked at and the first few are
    /// synced. As many as `limit` may be.
    #[cfg(feature = "screenshot")]
    pub fn preview(picked: usize, limit: usize, cx: &mut Context<Self>) -> Self {
        use super::preview;
        let (id, name) = preview::player();
        let mut page = Self::unread(id, name, cx);
        let library: Vec<_> = preview::library().into_iter().map(Kept::new).collect();
        page.picked = Some(library[picked].skin.file.clone());
        let count = library.iter().filter(|kept| kept.skin.is_synced).count();
        page.cloud = Cloud::Keeps { count, limit };
        page.library = Loadable::Ready(library);
        page.worn = Worn::Known(Box::new(preview::wardrobe()));
        page.draw(cx);
        page
    }

    #[cfg(feature = "screenshot")]
    pub fn preview_sync_failed(&mut self, cx: &mut Context<Self>) {
        let offline = quadrant_core::error::ErrorCode::Network;
        self.sync_failed = Some(describe(offline.into()));
        cx.notify();
    }

    /// The question before the shown skin is deleted.
    #[cfg(feature = "screenshot")]
    pub fn preview_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(skin) = self.shown() {
            delete(skin, false, self.is_synced(skin), window, cx);
        }
    }

    /// Reads the library again, where the user may have put pictures.
    pub fn list(&mut self, cx: &mut Context<Self>) {
        self.library.reload();
        let read = |host: QuadrantHost| async move {
            let read = move || {
                let skins = host.minecraft().skins().list()?.into_iter();
                anyhow::Ok(skins.map(Kept::new).collect())
            };
            tokio::task::spawn_blocking(read).await?
        };
        let task = Backend::global(cx).run(cx, read);
        self.listing = cx.spawn(async move |page, cx| {
            let library = Loadable::from_result(task.await);
            let _ = page.update(cx, |page, cx| {
                page.show_library(library, cx);
                page.draw(cx);
            });
        });
        cx.notify();
    }

    fn show_library(&mut self, mut library: Loadable<Vec<Kept>>, cx: &mut App) {
        let old = match std::mem::replace(&mut self.library, Loadable::Idle) {
            Loadable::Ready(old) => old,
            _ => Vec::new(),
        };
        if let Loadable::Ready(new) = &library {
            self.follow_renamed(&old, new);
        }
        let old = old.into_iter();
        let mut old: HashMap<_, _> = old.map(|kept| (kept.skin.file.clone(), kept)).collect();
        if let Loadable::Ready(new) = &mut library {
            for kept in new {
                // What is on the screen already stays there.
                if let Some(same) = old.get_mut(&kept.skin.file)
                    && looks_like(&same.skin, &kept.skin)
                {
                    std::mem::swap(&mut same.figure, &mut kept.figure);
                }
            }
        }
        old.into_values().for_each(|kept| kept.figure.forget(cx));
        self.library = library;
    }

    /// Finds the picked skin and the worn one by their pictures again, whose
    /// names a sync can change.
    fn follow_renamed(&mut self, old: &[Kept], new: &[Kept]) {
        let worn = self.worn_file().map(str::to_string);
        for file in [self.picked.clone(), worn].into_iter().flatten() {
            let Some(was) = old.iter().find(|kept| kept.skin.file == file) else {
                continue;
            };
            let same = |kept: &&Kept| kept.skin.image == was.skin.image;
            let mut same = new.iter().filter(same).map(|kept| &kept.skin.file);
            let Some(now) = same.next() else {
                continue;
            };
            if *now == file || same.any(|now| *now == file) {
                continue;
            }
            self.follow_name(&file, now);
            if self.picked.as_ref() == Some(&file) {
                self.picked = Some(now.clone());
            }
        }
    }

    /// Asks Minecraft what the player wears.
    fn ask(&mut self, cx: &mut Context<Self>) {
        self.worn = Worn::Reading;
        let id = self.id;
        let task = Backend::global(cx).run(cx, move |host| async move {
            Ok(host.minecraft().wardrobe(id).await)
        });
        self.asking = cx.spawn(async move |page, cx| {
            let answer = task.await.unwrap_or_else(|error| Err(error.into()));
            let _ = page.update(cx, |page, cx| {
                match answer {
                    Ok(wardrobe) => page.worn = Worn::Known(Box::new(wardrobe)),
                    Err(error) => page.fail(error),
                }
                // What is worn may be new to the library.
                page.list(cx);
                page.draw(cx);
            });
        });
        cx.notify();
    }

    fn fail(&mut self, error: MinecraftError) {
        self.worn = match error {
            MinecraftError::PasswordRequired => Worn::Locked,
            MinecraftError::Failed(error) => Worn::Failed(describe(error)),
            error => Worn::Failed(known_words(&error)),
        };
    }

    fn ended(&mut self, op: &Op, result: &Result<Outcome, SharedString>, cx: &mut Context<Self>) {
        let is_mine = match op {
            Op::Wear(id, _) | Op::TakeOff(id) => *id == self.id,
            _ => true,
        };
        if !is_mine {
            return self.list(cx);
        }
        match result {
            // It is drawn once the library that has it is read.
            Ok(Ok(Did::Library { file: now, .. })) => {
                if let (Op::Change { file, .. }, Some(now)) = (op, now) {
                    self.follow_name(file, now);
                    self.note(file, |skin| skin.file = now.clone());
                }
                if self.picked.as_deref() == op.skin() {
                    self.picked = now.clone();
                }
                return self.list(cx);
            }
            Ok(Ok(Did::Added { file, .. })) => {
                self.picked = file.clone().or(self.picked.take());
                return self.list(cx);
            }
            Ok(Ok(Did::Synced(synced))) => {
                self.synced(op, synced, cx);
                return self.list(cx);
            }
            Ok(Ok(Did::Wears(wardrobe))) => {
                // Something else can have been picked since.
                let (skin, cape) = match op {
                    Op::Wear(_, outfit) => (outfit.skin.as_deref(), outfit.cape.clone()),
                    _ => (self.worn_file(), None),
                };
                if self.picked.as_deref() == skin {
                    self.picked = None;
                }
                if self.cape == cape {
                    self.cape = None;
                }
                self.worn = Worn::Known(wardrobe.clone());
            }
            Ok(Err(MinecraftError::PasswordRequired)) => self.worn = Worn::Locked,
            // Part of it may have worked, so what is shown may not be worn.
            _ if op.changes_look() => self.ask(cx),
            _ => {}
        }
        self.list(cx);
        self.draw(cx);
    }

    /// Notes what became of the skin in `file`, so that what is pressed before
    /// the library is read again is about the skin as it is now.
    fn note(&mut self, file: &str, change: impl Fn(&mut Skin)) {
        let library = match &mut self.library {
            Loadable::Ready(library) => library.as_mut_slice(),
            _ => &mut [],
        };
        let library = library.iter_mut().map(|kept| &mut kept.skin);
        let shown = self.figures.as_mut().map(|figures| &mut figures.skin);
        let skins = library.chain(shown).filter(|skin| skin.file == file);
        skins.for_each(change);
    }

    /// The skin that is worn may have another name now.
    fn follow_name(&mut self, file: &str, now: &str) {
        if let Worn::Known(wardrobe) = &mut self.worn
            && let Some(worn) = &mut wardrobe.skin
            && worn.file == file
        {
            worn.file = now.to_string();
        }
    }

    fn wardrobe(&self) -> Option<&Wardrobe> {
        match &self.worn {
            Worn::Known(wardrobe) => Some(wardrobe),
            Worn::Reading | Worn::Locked | Worn::Failed(_) => None,
        }
    }

    /// The file of the skin that is worn, if it is one of the library.
    fn worn_file(&self) -> Option<&str> {
        Some(&self.wardrobe()?.skin.as_ref()?.file)
    }

    fn worn_cape(&self) -> Option<&str> {
        Some(&self.wardrobe()?.look.cape()?.id)
    }

    /// The skin to look at, which is the picked one or the worn one.
    fn shown(&self) -> Option<&Skin> {
        let Loadable::Ready(library) = &self.library else {
            return None;
        };
        let find = |file: &str| library.iter().find(|kept| kept.skin.file == file);
        let picked = self.picked.as_deref().and_then(find);
        let shown = picked.or_else(|| self.worn_file().and_then(find))?;
        Some(&shown.skin)
    }

    /// The cape to look at it with.
    fn shown_cape(&self) -> Option<&str> {
        match &self.cape {
            Some(picked) => picked.as_deref(),
            None => self.worn_cape(),
        }
    }

    fn change(&self) -> Change {
        let Some(wardrobe) = self.wardrobe() else {
            return Change::Nothing;
        };
        let model = wardrobe.look.skin.as_ref().map(|worn| worn.model);
        let is_worn =
            |skin: &Skin| self.worn_file() == Some(&skin.file) && model == Some(skin.model);
        let figures = self.figures.as_ref();
        if figures.is_some_and(|figures| !is_worn(&figures.skin)) {
            Change::Skin
        } else if self.shown_cape() == self.worn_cape() {
            Change::Nothing
        } else if self.shown_cape().is_some() {
            Change::Cape
        } else {
            Change::NoCape
        }
    }

    fn pick(&mut self, file: String, cx: &mut Context<Self>) {
        self.picked = Some(file);
        // It goes with the cape it was last worn with, if the player has that.
        let cape = self.shown().and_then(|skin| skin.cape.clone());
        let is_theirs = |cape: &String| {
            let capes = self.wardrobe().map(|wardrobe| &wardrobe.look.capes);
            capes.is_some_and(|capes| capes.iter().any(|each| each.id == *cape))
        };
        self.cape = cape.filter(is_theirs).map(Some);
        self.draw(cx);
    }

    fn pick_cape(&mut self, cape: Option<String>, cx: &mut Context<Self>) {
        self.cape = Some(cape);
        self.draw(cx);
    }

    /// Draws the shown skin anew if it isn't drawn as it is now.
    fn draw(&mut self, cx: &mut Context<Self>) {
        let cape = self.shown_cape().map(str::to_string);
        let shown = self.shown().cloned();
        if let (Some(figures), Some(skin)) = (&mut self.figures, &shown)
            && figures.cape == cape
            && looks_like(&figures.skin, skin)
        {
            figures.skin = skin.clone();
        } else {
            let figures = shown.map(|skin| {
                let capes = self.wardrobe().map(|wardrobe| &wardrobe.capes);
                let picture = capes.and_then(|capes| capes.get(cape.as_ref()?));
                let figure =
                    |side| Picture::new(&skin.image.figure(skin.model, side, picture), LARGE);
                Figures {
                    front: figure(Side::Front),
                    back: figure(Side::Back),
                    skin,
                    cape,
                }
            });
            self.show_figures(figures, cx);
        }
        cx.notify();
    }

    fn show_figures(&mut self, figures: Option<Figures>, cx: &mut App) {
        if let Some(old) = std::mem::replace(&mut self.figures, figures) {
            old.front.forget(cx);
            old.back.forget(cx);
        }
    }

    /// Puts on what is picked.
    fn wear(&mut self, cx: &mut Context<Self>) {
        let skin = self.figures.as_ref();
        let outfit = Outfit {
            skin: skin.map(|figures| figures.skin.file.clone()),
            cape: self.cape.clone(),
        };
        InFlight::start(Op::Wear(self.id, outfit), cx);
    }

    /// Asks for pictures to keep.
    fn add(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("skinAdd")),
        });
        cx.spawn(async move |_, cx| {
            let chosen = dialog_choice(chosen.await);
            cx.update(|cx| match chosen {
                Ok(Some(pictures)) => {
                    InFlight::start(Op::Add(pictures), cx);
                }
                Ok(None) => {}
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let whose = Whose {
            id: self.id,
            name: Some(Prefs::hide(&self.name, cx)),
        };
        let page = cx.weak_entity();
        let then = move |_: &mut Window, cx: &mut App| {
            let _ = page.update(cx, |page, cx| page.ask(cx));
        };
        dialogs::unlock(&whose, then, window, cx);
    }
}

/// Whether both are drawn alike, whatever else is known of them.
fn looks_like(one: &Skin, other: &Skin) -> bool {
    one.image == other.image && one.model == other.model
}

fn open_folder(cx: &mut App) {
    let task = Backend::global(cx).run(cx, |host| async move {
        Ok(host.minecraft().skins().folder()?.to_path_buf())
    });
    cx.spawn(async move |cx| {
        let folder = task.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        });
    })
    .detach();
}

/// Whether something is being done to `skin`, so nothing else can be.
fn is_busy(skin: &Skin) -> impl Fn(&App) -> bool + use<> {
    let file = skin.file.clone();
    move |cx| InFlight::<Op>::is_any(cx, |op| op.skin() == Some(&file))
}

fn rename(skin: &Skin, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| {
        gpui_component::input::InputState::new(window, cx).default_value(skin.name().to_string())
    });
    let (typed, chosen) = (input.clone(), input.clone());
    let (file, waits) = (skin.file.clone(), is_busy(skin));
    Ask::new(t("skinRename"), t("rename"))
        .of_launcher()
        .open_form(
            move |_, _| dialogs::field("name", "skin-name", &input),
            move |cx| ready_if(!typed.read(cx).value().trim().is_empty(), waits(cx)),
            move |dialog, window, cx| {
                let change = SkinChange {
                    name: Some(chosen.read(cx).value().to_string()),
                    ..SkinChange::default()
                };
                window.close_dialog_by_id(dialog, cx);
                let file = file.clone();
                InFlight::start(Op::Change { file, change }, cx);
            },
            window,
            cx,
        );
}

fn delete(skin: &Skin, is_worn: bool, is_synced: bool, window: &mut Window, cx: &mut App) {
    let title = t_with("skinDeleteTitle", &[("name", skin.name())]);
    let text = if is_worn {
        "skinDeleteWornText"
    } else {
        "skinDeleteText"
    };
    let (file, waits) = (skin.file.clone(), is_busy(skin));
    Ask::destructive(title, t("delete"))
        .of_launcher()
        .open_form(
            move |_, _| {
                let synced = is_synced.then(|| {
                    div()
                        .debug_selector(|| "skin-delete-synced".into())
                        .child(t("skinDeleteSyncedText"))
                });
                v_flex().min_w_0().gap_3().child(t(text)).children(synced)
            },
            move |cx| ready_if(true, waits(cx)),
            move |dialog, window, cx| {
                window.close_dialog_by_id(dialog, cx);
                InFlight::start(Op::Delete(file.clone()), cx);
            },
            window,
            cx,
        );
}
