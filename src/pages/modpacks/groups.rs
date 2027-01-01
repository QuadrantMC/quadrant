//! The groups of the list: their headings, which fold, and the dialogs that put
//! an entry in one and rename one.

use std::{collections::HashSet, sync::Arc};

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, accesskit::Role, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    WindowExt as _, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use quadrant_core::entries::{EntryKey, groups::group_name};

#[cfg(feature = "launcher")]
use super::list::own_entries;
use super::{list::ModpackList, menu};
use crate::{
    arrangement::Arrangement,
    assets::MdIcon,
    dialog::{self, Ask, Ready},
    i18n::{t, t_with},
    local_packs::LocalPacks,
    pages::pack_ui::{muted, text_input},
    snackbar::{self, Action, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// The heading over the `count` entries of the group `name`, or of those in none.
/// A press folds it.
pub fn heading(
    name: Option<SharedString>,
    count: usize,
    folded: bool,
    cx: &mut Context<ModpackList>,
) -> Div {
    let p = theme::palette();
    let title = name.clone().unwrap_or_else(|| t("everythingElse"));
    let id = SharedString::from(match &name {
        Some(name) => format!("group:{name}"),
        None => "no-group".to_string(),
    });
    let selector = id.to_string();
    let toggled = name.clone();
    let heading = h_flex()
        .id(id)
        .debug_selector(move || selector)
        .role(Role::Button)
        .aria_label(title.clone())
        .aria_expanded(!folded)
        .tab_index(0)
        .focus_visible(|this| this.bg(p.control))
        .flex_1()
        .min_w_0()
        .h_8()
        .px_2()
        .gap_2()
        .rounded(theme::radius(0.5))
        .cursor_pointer()
        .child(widgets::fold_arrow("arrow", !folded, rems(1.25)))
        .child(
            widgets::heading(title)
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::BOLD),
        )
        .child(muted(count.to_string()).flex_none())
        .on_click(cx.listener(move |list, event: &ClickEvent, _, cx| {
            if !matches!(event, ClickEvent::Keyboard(_)) && list.closes_a_menu() {
                return;
            }
            let name = toggled.clone();
            Arrangement::change_groups(cx, move |groups| groups.fold(name.as_deref(), !folded));
        }));
    let more = name.map(|name| {
        let id = SharedString::from(format!("group-more:{name}"));
        let selector = id.to_string();
        menu::button(id, Tone::Control, Some(&name), false, cx)
            .size_8()
            .debug_selector(move || selector)
            .with_menu(move |menu, _, _| {
                let (renamed, removed) = (name.clone(), name.clone());
                menu.item(menu::entry(
                    "group-rename",
                    "renameGroupMenu",
                    MdIcon::Edit,
                    move |window, cx| rename(renamed.clone(), window, cx),
                ))
                .item(menu::entry(
                    "group-remove",
                    "removeGroup",
                    MdIcon::Close,
                    move |_, cx| remove(removed.clone(), cx),
                ))
            })
    });
    h_flex()
        // As tall with a button as without one.
        .h_8()
        .pl_6()
        .pr_8()
        .gap_2()
        .child(heading)
        .children(more)
}

/// Takes the group away and leaves what is in it, with a way back.
fn remove(name: SharedString, cx: &mut App) {
    let before = Arrangement::global(cx).read(cx).groups().clone();
    let text = t_with("groupRemoved", &[("name", &name)]);
    let removed = name.clone();
    Arrangement::change_groups(cx, move |groups| groups.remove(&removed));
    let undo = Action::new("undo", move |_, cx| {
        let (name, before) = (name.clone(), Arc::clone(&before));
        Arrangement::change_groups(cx, move |groups| groups.bring_back(&name, &before));
    });
    snackbar::offer(cx, SnackbarKind::Neutral, text, vec![undo]);
}

/// The groups that something in the list is in. What was deleted keeps its own
/// for when it comes back.
pub fn in_use(cx: &mut App) -> Vec<String> {
    let groups = Arrangement::global(cx).read(cx).groups().clone();
    let packs = LocalPacks::global(cx);
    let packs = packs
        .read(cx)
        .listed()
        .map(|pack| EntryKey::pack(&pack.name));
    let keys: Vec<_> = packs.collect();
    #[cfg(feature = "launcher")]
    let keys = {
        let own = own_entries(cx).into_iter();
        keys.into_iter()
            .chain(own.map(|info| EntryKey::own(info.instance.id())))
    };
    let used: HashSet<_> = keys
        .into_iter()
        .filter_map(|key| groups.of(&key).map(str::to_string))
        .collect();
    let names = groups.names().filter(|name| used.contains(*name));
    names.map(str::to_string).collect()
}

fn name_input(name: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t("groupName"))
            .default_value(name.to_string())
    })
}

fn name_field(name: &Entity<InputState>) -> Div {
    text_input("group-name", t("groupName"), name)
}

fn rename(name: SharedString, window: &mut Window, cx: &mut App) {
    let input = name_input(&name, window, cx);
    let (shown, typed) = (input.clone(), input.clone());
    let (current, arrangement) = (name.clone(), Arrangement::global(cx));
    let merges = move |cx: &App| {
        let other = arrangement.read(cx).groups();
        let other = other.named(&shown.read(cx).value());
        other.is_some_and(|other| other != current.as_ref())
    };
    let field = input.clone();
    Ask::new(t("renameGroup"), t("rename")).open_form(
        move |_, cx| {
            v_flex()
                .gap_2()
                .child(name_field(&field))
                .when(merges(cx), |this| this.child(muted(t("groupsMerge"))))
        },
        move |cx| match group_name(&typed.read(cx).value()) {
            Some(_) => Ready::Yes,
            None => Ready::No,
        },
        move |dialog, window, cx| {
            let Some(to) = group_name(&input.read(cx).value()) else {
                return;
            };
            window.close_dialog_by_id(dialog, cx);
            let name = name.clone();
            Arrangement::change_groups(cx, move |groups| groups.rename(&name, &to));
        },
        window,
        cx,
    );
}

#[derive(Clone, Debug, PartialEq)]
enum Chosen {
    Group(String),
    New,
    None,
}

struct Chooser {
    groups: Vec<String>,
    chosen: Chosen,
    /// Of a new group.
    name: Entity<InputState>,
    scroll: ScrollHandle,
}

impl Chooser {
    fn new(key: &EntryKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let groups = in_use(cx);
        let arrangement = Arrangement::global(cx);
        let chosen = match arrangement.read(cx).groups().of(key) {
            Some(group) => Chosen::Group(group.to_string()),
            None if groups.is_empty() => Chosen::New,
            None => Chosen::None,
        };
        let name = name_input("", window, cx);
        cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            groups,
            chosen,
            name,
            scroll: ScrollHandle::new(),
        }
    }

    /// The group that is chosen, or `None` while a new one has no name.
    fn read(&self, cx: &App) -> Option<Option<String>> {
        match &self.chosen {
            Chosen::Group(name) => Some(Some(name.clone())),
            Chosen::New => group_name(&self.name.read(cx).value()).map(Some),
            Chosen::None => Some(None),
        }
    }

    fn choice(
        &self,
        name: String,
        label: SharedString,
        choice: Chosen,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_chosen = self.chosen == choice;
        widgets::radio_row(
            SharedString::from(name),
            is_chosen,
            label,
            None,
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.chosen = choice.clone();
                if this.chosen == Chosen::New {
                    this.name.update(cx, |name, cx| name.focus(window, cx));
                }
                cx.notify();
            }),
        )
    }
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.groups.is_empty() {
            return div().child(name_field(&self.name));
        }
        let mut choices = Vec::new();
        for name in self.groups.clone() {
            let choice = Chosen::Group(name.clone());
            let label = name.clone().into();
            let id = format!("choose-group:{name}");
            choices.push(self.choice(id, label, choice, cx).into_any_element());
        }
        let none = self.choice("choose-no-group".into(), t("noGroup"), Chosen::None, cx);
        choices.push(none.into_any_element());
        let new = self.choice("choose-new-group".into(), t("newGroup"), Chosen::New, cx);
        choices.push(new.into_any_element());
        let name = (self.chosen == Chosen::New).then(|| name_field(&self.name).mt_2());
        let choices = v_flex().mx(rems(-0.5)).children(choices);
        let choices = v_flex().child(choices).children(name);
        dialog::scrolling("groups", &self.scroll, dialog::room(window), [choices])
    }
}

/// Asks which group the entry `key` is in.
pub fn choose(key: EntryKey, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| Chooser::new(&key, window, cx));
    ask(key, t("moveToGroup"), form, window, cx);
}

/// Asks what the new group is called that the entry `key` goes into.
pub fn create(key: EntryKey, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let mut form = Chooser::new(&key, window, cx);
        form.groups.clear();
        form.chosen = Chosen::New;
        form
    });
    ask(key, t("newGroup"), form, window, cx);
}

/// Puts the entry `key` into `group`, or into none.
pub fn put(key: EntryKey, group: Option<String>, cx: &mut App) {
    Arrangement::change_groups(cx, move |groups| {
        groups.put(&key, group.as_deref());
        // So that it is seen where it went.
        groups.fold(groups.of(&key).map(str::to_string).as_deref(), false);
    });
}

fn ask(
    key: EntryKey,
    title: SharedString,
    form: Entity<Chooser>,
    window: &mut Window,
    cx: &mut App,
) {
    let (shown, asked) = (form.clone(), form.clone());
    Ask::new(title, t("move")).open_form(
        move |_, _| shown.clone(),
        move |cx| match asked.read(cx).read(cx) {
            Some(_) => Ready::Yes,
            None => Ready::No,
        },
        move |dialog, window, cx| {
            let Some(group) = form.read(cx).read(cx) else {
                return;
            };
            window.close_dialog_by_id(dialog, cx);
            put(key.clone(), group, cx);
        },
        window,
        cx,
    );
}
