//! The dialogs that create a modpack and change its version.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    IndexPath, WindowExt as _,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectState},
    v_flex,
};
use quadrant_core::{
    install::moving::MoveTarget,
    models::{LocalModpack, ModLoader, stated_version},
    pack_dir::{clean_name, strip_refused_characters},
};

use super::{
    moving,
    op::{Op, Outcome},
    pill,
};
use crate::{
    dialog::{Ask, Ready},
    i18n::t,
    loadable::Loadable,
    minecraft_versions::MinecraftVersions,
    ops::InFlight,
    theme::{self, Tone},
    widgets::{self, Choice},
};

/// What the create dialog submits.
#[derive(Clone, Debug, PartialEq)]
pub struct NewModpack {
    pub name: String,
    pub version: String,
    pub loader: ModLoader,
}

impl NewModpack {
    /// The dialog's fields, tidied, or the locale key saying why they can't be
    /// submitted yet. A new pack requires a loader too; an existing one may
    /// predate that choice.
    pub fn parse(
        name: &str,
        version: &str,
        loader: Option<ModLoader>,
        is_create: bool,
    ) -> Result<Self, &'static str> {
        let name = clean_name(name).ok_or("modpackNameRequired")?;
        let version = version.trim().to_string();
        if version.is_empty() {
            return Err("modpackVersionRequired");
        }
        let loader = loader.unwrap_or(ModLoader::Unknown);
        if is_create && loader == ModLoader::Unknown {
            return Err("modpackLoaderRequired");
        }
        Ok(Self {
            name,
            version,
            loader,
        })
    }

    /// What the snackbar says of a saved modpack.
    pub fn summary(&self) -> SharedString {
        format!("{} | {} | {}", self.name, self.version, self.loader).into()
    }
}

/// The version field: a list when the release list loaded, otherwise free
/// text so a modpack can still be created offline.
#[derive(Clone)]
pub(super) enum VersionField {
    Pick(Entity<SelectState<SearchableVec<SharedString>>>),
    Type(Entity<InputState>),
}

impl VersionField {
    pub(super) fn value(&self, cx: &App) -> String {
        match self {
            VersionField::Pick(select) => select
                .read(cx)
                .selected_value()
                .map(ToString::to_string)
                .unwrap_or_default(),
            VersionField::Type(input) => input.read(cx).value().to_string(),
        }
    }
}

#[derive(Clone)]
struct ModpackForm {
    name: Entity<InputState>,
    version: VersionField,
    loader: Entity<SelectState<Vec<Choice<ModLoader>>>>,
}

impl ModpackForm {
    /// What an existing modpack is to be for.
    fn target(&self, cx: &App) -> Option<MoveTarget> {
        Some(MoveTarget {
            minecraft: stated_version(&self.version.value(cx))?.to_string(),
            loader: *self.loader.read(cx).selected_value()?,
        })
    }

    fn submit(&self, is_create: bool, cx: &App) -> Result<NewModpack, &'static str> {
        NewModpack::parse(
            &self.name.read(cx).value(),
            &self.version.value(cx),
            self.loader.read(cx).selected_value().copied(),
            is_create,
        )
    }
}

pub fn create(window: &mut Window, cx: &mut App) {
    open_form(None, window, cx);
}

/// Asks for another version and loader. What it is called is asked with its icon.
pub fn edit(modpack: Arc<LocalModpack>, window: &mut Window, cx: &mut App) {
    open_form(Some(modpack), window, cx);
}

/// A field for the name of a modpack, which has none of what a folder's can't
/// have as long as the subscription is kept.
pub(super) fn folder_name(
    name: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let sanitizes = window.subscribe(&input, cx, |input, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::Change) {
            let raw = input.read(cx).value();
            let clean = strip_refused_characters(&raw);
            if clean != raw.as_str() {
                input.update(cx, |state, cx| state.set_value(clean, window, cx));
            }
        }
    });
    (input, sanitizes)
}

/// The version field for a new modpack, or with the `version` of one.
pub(super) fn version_field(
    version: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> VersionField {
    match MinecraftVersions::refresh(cx).read(cx).list() {
        Loadable::Ready(versions) => {
            let current = version.and_then(stated_version);
            // A snapshot isn't among the releases.
            let missing = current.filter(|current| !versions.iter().any(|each| each == current));
            let versions: Vec<_> = missing
                .into_iter()
                .chain(versions.iter().map(String::as_str))
                .map(|version| SharedString::from(version.to_string()))
                .collect();
            let selected = versions
                .iter()
                .position(|each| Some(each.as_ref()) == current)
                .unwrap_or_default();
            let versions = SearchableVec::new(versions);
            VersionField::Pick(cx.new(|cx| {
                SelectState::new(
                    versions,
                    Some(IndexPath::default().row(selected)),
                    window,
                    cx,
                )
                .searchable(true)
            }))
        }
        Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => {
            VersionField::Type(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("1.21.1")
                    .default_value(version.unwrap_or_default().to_string())
            }))
        }
    }
}

/// Creates a modpack, or updates `editing` when there is one.
fn open_form(editing: Option<Arc<LocalModpack>>, window: &mut Window, cx: &mut App) {
    let version = version_field(editing.as_ref().map(|it| it.version.as_str()), window, cx);
    let loader = editing
        .as_ref()
        .and_then(|modpack| {
            ModLoader::KNOWN
                .iter()
                .position(|each| *each == modpack.mod_loader)
        })
        .map(|row| IndexPath::default().row(row));
    let name = editing.as_ref().map(|modpack| modpack.name.clone());
    let (name_input, sanitizes) = folder_name(name.unwrap_or_default(), window, cx);
    let form = ModpackForm {
        name: name_input,
        version,
        loader: cx.new(|cx| {
            let loaders = ModLoader::KNOWN.map(|loader| Choice::new(loader.to_string(), loader));
            SelectState::new(loaders.to_vec(), loader, window, cx)
        }),
    };
    let original = editing.as_ref().map(|modpack| modpack.name.clone());
    let is_create = original.is_none();
    let (title, confirm) = if is_create {
        (t("newModpack"), t("createInstanceConfirm"))
    } else {
        (t("versionAndLoader"), t("save"))
    };
    let body = {
        let form = form.clone();
        move |_: &mut Window, cx: &mut App| {
            let _ = &sanitizes;
            v_flex()
                .gap_4()
                .when(is_create, |this| {
                    let name = pill(Input::new(&form.name).appearance(false));
                    this.child(field(t("name"), name))
                })
                .child(version_and_loader(&form.version, &form.loader, false))
                .children(
                    editing
                        .as_ref()
                        .and_then(|modpack| offer_move(modpack, form.target(cx)?, cx)),
                )
                .when_some(form.submit(is_create, cx).err(), |this, key| {
                    this.child(
                        div()
                            .text_sm()
                            .text_color(theme::palette().text_muted)
                            .child(t(key)),
                    )
                })
        }
    };
    let ready = {
        let (form, ops) = (form.clone(), InFlight::<Op>::global(cx));
        move |cx: &App| {
            if ops.read(cx).any(Op::saves) {
                Ready::Working
            } else if form.submit(is_create, cx).is_err() {
                Ready::No
            } else {
                Ready::Yes
            }
        }
    };
    let save = move |dialog, window: &mut Window, cx: &mut App| {
        let Ok(new) = form.submit(is_create, cx) else {
            return;
        };
        let op = match &original {
            Some(from) => Op::Update {
                from: from.clone(),
                to: new,
            },
            None => Op::Create(new),
        };
        let handle = window.window_handle();
        let saved = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
            if result.is_ok() {
                let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(dialog, cx));
            }
        };
        start(op, saved, cx);
    };
    Ask::new(title, confirm).open_form(body, ready, save, window, cx);
}

/// The version and the loader beside each other.
pub(super) fn version_and_loader(
    version: &VersionField,
    loader: &Entity<SelectState<Vec<Choice<ModLoader>>>>,
    is_fixed: bool,
) -> Div {
    let version = match version {
        VersionField::Pick(select) => {
            let select = Select::new(select).appearance(false).disabled(is_fixed);
            pill(select).into_any_element()
        }
        VersionField::Type(input) => {
            let input = Input::new(input).appearance(false).disabled(is_fixed);
            pill(input).into_any_element()
        }
    };
    let loader = Select::new(loader).placeholder("-").appearance(false);
    let loader = pill(loader.disabled(is_fixed));
    div()
        .grid()
        .grid_cols(2)
        .gap_4()
        .child(field(t("minecraftVersion"), version))
        .child(field(t("loader"), loader))
}

/// Says that the mods of `modpack` stay as they are once it is for `target`, and
/// leads to where they don't.
fn offer_move(modpack: &Arc<LocalModpack>, target: MoveTarget, cx: &App) -> Option<Div> {
    let is_same = target.minecraft == modpack.version && target.loader == modpack.mod_loader;
    if is_same || modpack.mods.is_empty() {
        return None;
    }
    let pack = modpack.clone();
    let button =
        widgets::small_pill_button("edit-move", Tone::Control, t("editMakeCopy"), None, cx)
            .debug_selector(|| "edit-move".into())
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                moving::open(pack.clone(), Some(target.clone()), window, cx);
            });
    Some(widgets::note_with(
        widgets::note(t("editKeepsMods")),
        Some(button),
    ))
}

/// Starts what the form asks for.
pub(super) fn start(
    op: Op,
    then: impl FnOnce(&Result<Outcome, SharedString>, &mut App) + 'static,
    cx: &mut App,
) {
    // Another version can suit another instance better.
    #[cfg(feature = "launcher")]
    if let Op::Update { from, .. } = &op {
        let from = from.clone();
        let start = |cx: &mut App| {
            InFlight::start_then(op, then, cx);
        };
        return crate::instances::Instances::settle_modpack(&from, start, cx);
    }
    InFlight::start_then(op, then, cx);
}

pub(super) fn field(label: SharedString, control: impl IntoElement) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .gap_1p5()
        .child(div().font_weight(FontWeight::BOLD).child(label))
        .child(control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pages::{modpacks::ModpacksPage, search::logic::tests::modpack},
        test_app::{open, wait_for},
    };

    #[gpui::test]
    fn a_start_without_a_connection_is_made_up_for(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(dir.path(), cx, ModpacksPage::new);
        cx.run_until_parked();
        let versions = cx.update(|_, cx| MinecraftVersions::refresh(cx));
        let offline = |cx: &mut gpui::VisualTestContext| {
            versions.update(cx, |versions, cx| versions.fail(cx));
        };
        let read_again = |cx: &mut gpui::VisualTestContext| {
            versions.read_with(cx, |versions, _| {
                !matches!(versions.list(), Loadable::Failed(_))
            })
        };

        offline(&mut cx);
        page.update(&mut cx, |page, cx| page.revalidate(cx));
        assert!(read_again(&mut cx), "as the page is shown again");

        offline(&mut cx);
        for button in ["list-menu", "menu-reload"] {
            let at = cx.debug_bounds(button).unwrap().center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        }
        assert!(read_again(&mut cx), "by the menu");

        offline(&mut cx);
        cx.update(|_, cx| InFlight::start(Op::Clear, cx));
        wait_for(&mut cx, "clearing", |cx| {
            cx.update(|_, cx| !InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Clear)))
        });

        offline(&mut cx);
        cx.update(create);
        assert!(read_again(&mut cx), "as a form opens");
    }

    #[gpui::test]
    fn the_update_dialog_keeps_a_version_the_list_lacks(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open(dir.path(), cx, |_, _| gpui::Empty);
        let versions = cx.update(|_, cx| MinecraftVersions::refresh(cx));
        wait_for(&mut cx, "the versions", |cx| {
            versions.read_with(cx, |versions, _| {
                matches!(versions.list(), Loadable::Ready(_))
            })
        });
        // The list has 1.21.1 and 1.20.1, and a folder without a manifest has none.
        for (version, picked) in [("1.20.1", "1.20.1"), ("24w14a", "24w14a"), ("-", "1.21.1")] {
            let pack = modpack("Pack", version, ModLoader::Fabric);
            let shown =
                cx.update(|window, cx| version_field(Some(&pack.version), window, cx).value(cx));
            assert_eq!(shown, picked);
        }
    }

    #[test]
    fn create_form_validates_and_sanitizes_fields() {
        let pack = NewModpack::parse("  Pack:<> ", " 1.21.1 ", Some(ModLoader::Quilt), true);
        assert_eq!(
            pack,
            Ok(NewModpack {
                name: "Pack".into(),
                version: "1.21.1".into(),
                loader: ModLoader::Quilt,
            })
        );
        assert_eq!(pack.unwrap().summary(), "Pack | 1.21.1 | Quilt");
        assert_eq!(
            NewModpack::parse(" ", "1.21.1", Some(ModLoader::Quilt), true),
            Err("modpackNameRequired")
        );
        assert_eq!(
            NewModpack::parse("Pack", "", Some(ModLoader::Quilt), true),
            Err("modpackVersionRequired")
        );
        assert_eq!(
            NewModpack::parse("Pack", "1.21.1", None, true),
            Err("modpackLoaderRequired")
        );
        // Existing modpacks may predate a loader choice and stay editable.
        assert_eq!(
            NewModpack::parse("Pack", "1.21.1", None, false),
            Ok(NewModpack {
                name: "Pack".into(),
                version: "1.21.1".into(),
                loader: ModLoader::Unknown,
            })
        );
    }
}
