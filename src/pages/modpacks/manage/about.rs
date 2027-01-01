//! What the user says of a modpack: its name and icon, its group in the list, its
//! tags and its note.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, rems,
};
use gpui_component::{
    Icon, h_flex,
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
};
use quadrant_core::{entries::EntryKey, models::LocalModpack};
use quadrant_host::NotesPlace;

use super::{Action, Manage, State, row, section};
use crate::{
    arrangement::Arrangement,
    assets::MdIcon,
    i18n::{t, t_with},
    pages::{
        entry_icon::{Size, beside, entry_icon},
        modpacks::{
            groups,
            look::{self, Of},
            menu::{self, as_it_is_now},
        },
        pack_ui::{field, muted},
    },
    theme::Tone,
    widgets,
};

impl Manage {
    pub(super) fn about(
        &self,
        modpack: &Arc<LocalModpack>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = field(t("note"), self.note.clone());
        let tags = field(t("tags"), self.tags.clone());
        section(
            "manage-about",
            Some("manageAbout"),
            [
                self.look(modpack, state, cx),
                self.group(modpack, cx),
                tags.into_any_element(),
                note.into_any_element(),
                v_flex()
                    .gap_2()
                    .child(self.about_place(cx))
                    .children(self.only_here(cx))
                    .into_any_element(),
            ],
        )
    }

    fn look(
        &self,
        modpack: &Arc<LocalModpack>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let of = modpack.clone();
        let words = Action {
            hint: modpack.name.clone().into(),
            ..Action::new(
                "manage-look",
                "nameAndIcon",
                "nameAndIcon",
                "changeEllipsis",
            )
        }
        .unless(state.changes())
        .row(
            move |window, cx| look::open(Of::Pack(as_it_is_now(&of, cx)), window, cx),
            cx,
        );
        let key = EntryKey::pack(&modpack.name);
        let icon = entry_icon(&key, &modpack.name, Size::Row, cx);
        beside(icon, div().child(words), Size::Row).into_any_element()
    }

    /// The group the modpack is in, which a press changes.
    fn group(&self, modpack: &LocalModpack, cx: &mut Context<Self>) -> AnyElement {
        let key = EntryKey::pack(&modpack.name);
        let arrangement = Arrangement::global(cx);
        let now = arrangement.read(cx).groups().of(&key).map(str::to_string);
        let shown = now.clone().map_or_else(|| t("noGroup"), SharedString::from);
        let label = h_flex()
            .min_w_0()
            .gap_1p5()
            .child(
                div()
                    .min_w_0()
                    .max_w(rems(12.))
                    .truncate()
                    .text_sm()
                    .child(shown.clone()),
            )
            .child(Icon::new(MdIcon::ExpandMore).size_5().flex_none());
        let button = widgets::filled("manage-group", Tone::Control, cx)
            .debug_selector(|| "manage-group".into())
            .h_10()
            .pl_4()
            .pr_3()
            .child(label)
            .accessibility_label(t_with("groupIs", &[("name", &shown)]))
            .with_menu(move |menu, window, cx| {
                fill(menu::fits(menu, window), &key, now.as_deref(), cx)
            });
        row(t("group"), muted(t("manageGroupHint")), button).into_any_element()
    }

    /// Who sees the tags and the note, and where they are. It takes its room at
    /// once.
    fn about_place(&self, cx: &App) -> Div {
        let text = match self.place.known {
            _ if self.is_left_out(cx) => "manageNotesHere",
            Some(NotesPlace::OnlyHere) => "manageNotesHere",
            Some(NotesPlace::OnlyHereUntilSynced) => "manageNotesUntilSynced",
            Some(NotesPlace::OnlyHereSoFar) => "manageNotesSoFar",
            Some(NotesPlace::Synced) => "manageNotesSynced",
            None => return muted(t("manageNotesSynced")).invisible(),
        };
        muted(t(text)).debug_selector(|| text.into())
    }

    /// Whether it would be synced if the note were shorter.
    fn is_left_out(&self, cx: &App) -> bool {
        let is_synced = matches!(
            self.place.known,
            Some(NotesPlace::Synced | NotesPlace::OnlyHereSoFar)
        );
        is_synced && self.note.read(cx).is_too_long_to_sync()
    }

    /// What is said of a note that an account wouldn't take.
    fn only_here(&self, cx: &App) -> Option<Div> {
        let note = self
            .is_left_out(cx)
            .then(|| widgets::note(t("noteTooLongToSync")))?;
        Some(note.debug_selector(|| "note-too-long-to-sync".into()))
    }
}

/// Every group, no group and a new one.
fn fill(menu: PopupMenu, key: &EntryKey, now: Option<&str>, cx: &mut App) -> PopupMenu {
    let choice = |selector: String, label: SharedString, group: Option<String>| {
        let is_now = group.as_deref() == now;
        let (key, shown) = (key.clone(), label.clone());
        PopupMenuItem::element(move |_, _| {
            let selector = selector.clone();
            div().debug_selector(move || selector).child(shown.clone())
        })
        .accessibility_label(label)
        .checked(is_now)
        .on_click(move |_, _, cx| groups::put(key.clone(), group.clone(), cx))
    };
    let groups = groups::in_use(cx).into_iter();
    let mut menu = groups.fold(menu, |menu, name| {
        let label = SharedString::from(name.clone());
        menu.item(choice(format!("group-{name}"), label, Some(name)))
    });
    menu = menu.item(choice("group-none".into(), t("noGroup"), None));
    let key = key.clone();
    menu.separator().item(menu::entry(
        "group-new",
        "newGroupMenu",
        MdIcon::Add,
        move |window, cx| groups::create(key.clone(), window, cx),
    ))
}
