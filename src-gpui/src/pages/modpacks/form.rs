//! The dialogs that create and edit a modpack, after the desktop app's
//! `ModpackEditDialog`.

use std::{rc::Rc, sync::Arc};

use gpui::{
    App, AppContext as _, Entity, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    IndexPath, WindowExt as _,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectState},
    v_flex,
};
use quadrant_core::{
    models::{LocalModpack, ModLoader},
    pack_dir::{clean_name, strip_refused_characters},
};

use super::{
    op::{Op, Outcome},
    pill,
};
use crate::{
    dialog::{Ask, Ready},
    i18n::t,
    loadable::Loadable,
    minecraft_versions::MinecraftVersions,
    ops::InFlight,
    theme,
    widgets::Choice,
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

    /// The desktop app's confirmation of a saved modpack.
    pub fn summary(&self) -> SharedString {
        format!("{} | {} | {}", self.name, self.version, self.loader).into()
    }
}

/// The version field: a list when the release list loaded, otherwise free
/// text so a modpack can still be created offline.
#[derive(Clone)]
enum VersionField {
    Pick(Entity<SelectState<SearchableVec<SharedString>>>),
    Type(Entity<InputState>),
}

impl VersionField {
    fn value(&self, cx: &App) -> String {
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

pub fn edit(modpack: Arc<LocalModpack>, window: &mut Window, cx: &mut App) {
    open_form(Some(modpack), window, cx);
}

/// Creates a modpack, or updates `editing` when there is one.
fn open_form(editing: Option<Arc<LocalModpack>>, window: &mut Window, cx: &mut App) {
    let version = match MinecraftVersions::refresh(cx).read(cx).list() {
        Loadable::Ready(versions) => {
            let selected = editing
                .as_ref()
                .and_then(|modpack| versions.iter().position(|each| *each == modpack.version))
                .unwrap_or_default();
            let versions: Vec<_> = versions.iter().map(SharedString::from).collect();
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
            let typed = editing.as_ref().map(|modpack| modpack.version.clone());
            VersionField::Type(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("1.21.1")
                    .default_value(typed.unwrap_or_default())
            }))
        }
    };
    let loader = editing
        .as_ref()
        .and_then(|modpack| {
            ModLoader::KNOWN
                .iter()
                .position(|each| *each == modpack.mod_loader)
        })
        .map(|row| IndexPath::default().row(row));
    let name = editing.as_ref().map(|modpack| modpack.name.clone());
    let name_input =
        cx.new(|cx| InputState::new(window, cx).default_value(name.unwrap_or_default()));
    // Strip characters invalid in folder names as the user types.
    let sanitize_sub =
        Rc::new(
            window.subscribe(&name_input, cx, |input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let raw = input.read(cx).value();
                    let clean = strip_refused_characters(&raw);
                    if clean != raw.as_str() {
                        input.update(cx, |state, cx| state.set_value(clean, window, cx));
                    }
                }
            }),
        );
    let form = ModpackForm {
        name: name_input,
        version,
        loader: cx.new(|cx| {
            let loaders = ModLoader::KNOWN.map(|loader| Choice::new(loader.to_string(), loader));
            SelectState::new(loaders.to_vec(), loader, window, cx)
        }),
    };
    let original = editing.map(|modpack| modpack.name.clone());
    let is_create = original.is_none();
    let (title, name_label) = if is_create {
        (t("createModpack"), t("name"))
    } else {
        (t("update"), t("chooseModpack"))
    };
    let body = {
        let form = form.clone();
        move |_: &mut Window, cx: &mut App| {
            let _keep_sanitize = &sanitize_sub;
            let version_field = match &form.version {
                VersionField::Pick(select) => {
                    pill(Select::new(select).appearance(false)).into_any_element()
                }
                VersionField::Type(input) => {
                    pill(Input::new(input).appearance(false)).into_any_element()
                }
            };
            v_flex()
                .gap_4()
                .when(!is_create, |this| this.child(t("updateModpackDetails")))
                .child(field(t("chooseVersion"), version_field))
                .child(field(
                    t("choosePreferredAPI"),
                    pill(Select::new(&form.loader).placeholder("-").appearance(false)),
                ))
                .child(field(
                    name_label.clone(),
                    pill(Input::new(&form.name).appearance(false)),
                ))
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
        InFlight::start_then(op, saved, cx);
    };
    Ask::new(title.clone(), title).open_form(body, ready, save, window, cx);
}

fn field(label: SharedString, control: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(label))
        .child(control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pages::modpacks::ModpacksPage,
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
        let reload = cx.debug_bounds("refresh").unwrap().center();
        cx.simulate_click(reload, Default::default());
        assert!(read_again(&mut cx), "by the reload button");

        offline(&mut cx);
        let clear = cx.debug_bounds("clear").unwrap().center();
        cx.simulate_click(clear, Default::default());
        let empty = dir.path().join("mc/modpacks/free/modConfigV2.json");
        wait_for(&mut cx, "the empty modpack", |_| empty.exists());

        offline(&mut cx);
        cx.update(create);
        assert!(read_again(&mut cx), "as a form opens");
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
