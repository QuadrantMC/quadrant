//! The user's own notes: how a card, a page and a row show the note and the
//! tags of a modpack or of a mod in it, and the dialog that writes them.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, ScrollHandle, SharedString, Styled as _,
    Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, WindowExt as _,
    dialog::DialogId,
    h_flex,
    input::{InputEvent, InputState, Textarea, TextareaState},
    v_flex,
};
use quadrant_core::{
    models::{LocalModpack, Note, each_tag, is_same_tag},
    modpacks::items::PackItem,
};
use quadrant_host::NotesPlace;

use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    pages::pack_ui::{field, muted, text_input},
    snackbar::{self, SnackbarKind},
    theme::{self, Colors},
    widgets,
};

/// How many lines of a note a page shows. All of it is in the dialog.
const LINES: usize = 4;
/// How many of the tags that are in use the dialog offers.
const OFFERED: usize = 12;

/// Does something with the tag it is given: [`search_for`](quadrant_core::models::search_for) it, mostly.
pub type Find = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The `tags` side by side, if there are any. With `find`, a press on one finds
/// what else has it. `of` tells them from those of the others on the screen.
pub fn tags(of: &str, tags: &[String], find: Option<&Find>, cx: &App) -> Option<Div> {
    if tags.is_empty() {
        return None;
    }
    let p = theme::palette();
    let shown = tags.iter().map(|tag| {
        let Some(find) = find else {
            let badge = widgets::badge(tag.clone(), Some(MdIcon::Label), p.control, p.text_soft);
            return badge.max_w_full().into_any_element();
        };
        let id = ElementId::Name(format!("tag:{of}:{tag}").into());
        let selector = format!("tag-{tag}");
        let (find, tag) = (find.clone(), SharedString::from(tag.clone()));
        let name = t_with("findTag", &[("tag", &tag)]);
        widgets::colored(id, Colors::new(p.control, p.control_hover, p.text_soft), cx)
            .debug_selector(move || selector)
            .h_6()
            .px_2()
            .gap_1()
            .max_w_full()
            .rounded(theme::radius_pill())
            .child(Icon::new(MdIcon::Label).size_3())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child(tag.clone()),
            )
            .accessibility_label(name.clone())
            .tooltip(name)
            .on_click(move |_, window, cx| find(&tag, window, cx))
            .into_any_element()
    });
    let row = h_flex()
        .flex_wrap()
        .gap_1()
        // What they are on may open something itself.
        .when(find.is_some(), |this| {
            this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        });
    Some(row.children(shown))
}

/// The lines of `text` in which there is something.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|line| !line.trim().is_empty())
}

/// What a mod's row says of its `note`: the tags, then the start of the text.
pub fn in_row(of: &str, note: &Note, find: Option<&Find>, cx: &App) -> Option<Div> {
    if note.is_empty() {
        return None;
    }
    let start = lines(&note.text).next();
    let text = start.map(|line| {
        muted(line.to_string())
            .debug_selector(|| "row-note".into())
            .flex_1()
            .flex_basis(rems(10.))
            .min_w_0()
            .truncate()
    });
    Some(
        h_flex()
            .flex_wrap()
            .min_w_0()
            .pt_1()
            .gap_x_2()
            .gap_y_1()
            .children(tags(of, &note.tags, find, cx))
            .children(text),
    )
}

/// The note of `modpack` on its page, which a press on it changes.
pub fn on_page(modpack: &LocalModpack, cx: &App) -> Option<Div> {
    let note = &modpack.notes.pack;
    if note.is_empty() {
        return None;
    }
    let p = theme::palette();
    let name = modpack.name.clone();
    let change = widgets::colored(
        "change-note",
        Colors::new(p.control, p.control_hover, p.text),
        cx,
    )
    .debug_selector(|| "change-note".into())
    .flex_none()
    .size_8()
    .p_0()
    .rounded(theme::radius_pill())
    .child(Icon::new(MdIcon::Edit).size_4())
    .accessibility_label(t("noteAndTags"))
    .tooltip(t("noteAndTags"))
    .on_click(move |_, window, cx| open(&name, None, window, cx));
    let text = (!note.text.is_empty()).then(|| {
        div()
            .debug_selector(|| "page-note".into())
            .text_sm()
            .line_clamp(LINES)
            .text_ellipsis()
            .child(lines(&note.text).collect::<Vec<_>>().join("\n"))
    });
    let written = v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .children(text)
        .children(tags("page", &note.tags, None, cx));
    Some(
        h_flex()
            .debug_selector(|| "pack-note".into())
            .mt_2()
            .items_start()
            .gap_2()
            .child(written)
            .child(change),
    )
}

/// A mod whose note is changed, and what it is called.
pub type OfMod = (PackItem, SharedString);

struct NoteForm {
    modpack: String,
    item: Option<PackItem>,
    text: Entity<TextareaState>,
    tags: Entity<InputState>,
    /// What others have, so that one thing gets one tag.
    in_use: Vec<String>,
    /// What was there when the dialog opened.
    before: Note,
    /// What is typed, or why it can't be kept.
    written: Result<Note, SharedString>,
    saves: bool,
    /// Where else the note is, once that is known.
    place: Option<NotesPlace>,
    scroll: ScrollHandle,
}

impl NoteForm {
    fn new(
        modpack: &str,
        item: Option<PackItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx);
        let pack = packs.named(modpack);
        let (note, in_use) = match &item {
            None => {
                let note = pack.map(|pack| pack.notes.pack.clone());
                let all = packs.listed().flat_map(|pack| &pack.notes.pack.tags);
                (note, each_tag(all))
            }
            Some(item) => {
                let mut mods = pack.into_iter().flat_map(|pack| &pack.mods);
                let entry = mods.find(|entry| PackItem::of(entry) == *item);
                let note = pack
                    .zip(entry)
                    .and_then(|(pack, entry)| pack.notes.of(entry));
                let all = pack.map(|pack| pack.mod_tags()).unwrap_or_default();
                (note.cloned(), all)
            }
        };
        let note = note.unwrap_or_default();
        let before = note.clone();
        let written = Ok(note.clone());
        let asks = match &item {
            None => "notePlaceholder",
            Some(_) => "notePlaceholderMod",
        };
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 7)
                .placeholder(t(asks))
                .default_value(note.text)
        });
        let tags = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("tagsPlaceholder"))
                .default_value(note.tags.join(", "))
        });
        let changed = |this: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                this.read(cx);
            }
        };
        cx.subscribe(&text, move |this, _, event, cx| changed(this, event, cx))
            .detach();
        cx.subscribe(&tags, move |this, _, event, cx| changed(this, event, cx))
            .detach();
        let (of, about) = (modpack.to_string(), item.clone());
        let place = Backend::global(cx).run(cx, move |host| async move {
            host.place_of_notes(&of, about.as_ref())
        });
        cx.spawn(async move |this, cx| {
            let place = place.await.unwrap_or(NotesPlace::OnlyHere);
            let _ = this.update(cx, |this, cx| {
                this.place.get_or_insert(place);
                cx.notify();
            });
        })
        .detach();
        Self {
            modpack: modpack.to_string(),
            item,
            text,
            tags,
            in_use,
            before,
            written,
            saves: false,
            place: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let tags = self.tags.read(cx).value();
        let note = Note {
            text: self.text.read(cx).value().to_string(),
            tags: match tags == self.before.tags.join(", ") {
                true => self.before.tags.clone(),
                false => vec![tags.to_string()],
            },
        };
        self.written = note.cleaned_after(&self.before).map_err(describe);
        cx.notify();
    }

    /// Who else sees the note and where it is. It takes its room at once.
    fn about_place(&self) -> Div {
        let text = match self.place {
            _ if self.is_too_long_to_sync() => "notesStayHere",
            Some(NotesPlace::OnlyHere) => "notesStayHere",
            Some(NotesPlace::OnlyHereUntilSynced) => "notesStayUntilSynced",
            Some(NotesPlace::OnlyHereSoFar) => "notesStaySoFar",
            Some(NotesPlace::Synced) | None => "notesSynced",
        };
        muted(t(text))
            .debug_selector(|| text.into())
            .when(self.place.is_none(), |this| this.invisible())
    }

    /// Whether the note would be synced if it were shorter.
    fn is_too_long_to_sync(&self) -> bool {
        let written = self.written.as_ref();
        let is_synced = matches!(
            self.place,
            Some(NotesPlace::Synced | NotesPlace::OnlyHereSoFar)
        );
        is_synced && written.is_ok_and(Note::is_too_long_to_sync)
    }

    /// What keeps the note from being saved, or from the user's other computers.
    fn warning(&self) -> Option<Div> {
        let (text, name) = match &self.written {
            Err(why) => (why.clone(), "wrong-note"),
            Ok(_) if self.is_too_long_to_sync() => {
                (t("noteTooLongToSync"), "note-too-long-to-sync")
            }
            Ok(_) => return None,
        };
        Some(widgets::note(text).debug_selector(|| name.into()))
    }

    fn ready(&self) -> Ready {
        match (self.saves, &self.written) {
            (true, _) => Ready::Working,
            (false, Ok(_)) => Ready::Yes,
            (false, Err(_)) => Ready::No,
        }
    }

    fn save(&mut self, dialog: DialogId, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(written) = self.written.clone() else {
            return;
        };
        self.saves = true;
        cx.notify();
        let (modpack, item) = (self.modpack.clone(), self.item.clone());
        let before = self.before.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.save_note(&modpack, item.as_ref(), &before, &written)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saves = false;
                match result {
                    Ok(_) => {
                        LocalPacks::changed(cx);
                        window.close_dialog_by_id(dialog, cx);
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The tags in use that aren't written yet, each of which a press writes.
    fn offers(&self, cx: &mut Context<Self>) -> Option<Div> {
        let typed = self.tags.read(cx).value();
        let typed: Vec<_> = typed.split(',').map(str::trim).collect();
        let is_new = |tag: &&String| !typed.iter().any(|typed| is_same_tag(typed, tag));
        let offered: Vec<_> = self.in_use.iter().filter(is_new).cloned().collect();
        let form = cx.weak_entity();
        let add: Find = Rc::new(move |tag, window, cx| {
            let _ = form.update(cx, |form, cx| form.add(tag, window, cx));
        });
        let offered = &offered[..offered.len().min(OFFERED)];
        Some(tags("offered", offered, Some(&add), cx)?.debug_selector(|| "offered-tags".into()))
    }

    fn add(&mut self, tag: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.update(cx, |tags, cx| {
            let typed = tags.value();
            let typed = typed.trim().trim_end_matches(',');
            let all = match typed.is_empty() {
                true => tag.to_string(),
                false => format!("{typed}, {tag}"),
            };
            tags.set_value(all, window, cx);
        });
        self.read(cx);
    }
}

impl Render for NoteForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let length = self.text.read(cx).value().trim().chars().count();
        let count = div()
            .debug_selector(|| "note-length".into())
            .pt_1()
            .text_xs()
            .text_right()
            .text_color(match length > Note::MAX_TEXT {
                true => p.text_danger,
                false => p.text_muted,
            })
            .child(format!("{length} / {}", Note::MAX_TEXT));
        let text = div().debug_selector(|| "note-text".into()).child(
            theme::field(
                Textarea::new(&self.text)
                    .aria_label(t("note"))
                    .appearance(false)
                    .rounded(theme::radius_tile()),
            )
            .py_2(),
        );
        let tags = text_input("note-tags", t("tags"), &self.tags);
        let tags = v_flex()
            .gap_2()
            .child(tags)
            .child(muted(t("tagsHint")).text_size(px(12.)))
            .children(self.offers(cx));
        let parts = v_flex()
            .gap_4()
            .child(self.about_place())
            .child(field(t("note"), v_flex().child(text).child(count)))
            .child(field(t("tags"), tags));
        dialog::scrolling("note-form", &self.scroll, dialog::room(window), [parts])
    }
}

/// Asks for the note and the tags of `modpack`, or of a mod in it.
pub fn open(modpack: &str, of_mod: Option<OfMod>, window: &mut Window, cx: &mut App) {
    ask(modpack, of_mod, window, cx);
}

/// [`open`] with `text` typed in.
#[cfg(feature = "screenshot")]
pub fn open_typed(modpack: &str, text: String, window: &mut Window, cx: &mut App) {
    ask(modpack, None, window, cx).update(cx, |form, cx| {
        form.text
            .update(cx, |typed, cx| typed.set_value(text, window, cx));
        form.read(cx);
    });
}

/// The dialog with the note `kept`, which is in `place`.
#[cfg(feature = "screenshot")]
pub fn open_kept(
    modpack: &str,
    kept: String,
    place: NotesPlace,
    window: &mut Window,
    cx: &mut App,
) {
    ask(modpack, None, window, cx).update(cx, |form, cx| {
        form.place = Some(place);
        form.before.text.clone_from(&kept);
        form.text
            .update(cx, |typed, cx| typed.set_value(kept, window, cx));
        form.read(cx);
    });
}

fn ask(
    modpack: &str,
    of_mod: Option<OfMod>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<NoteForm> {
    let (item, name) = match of_mod {
        Some((item, name)) => (Some(item), name),
        None => (None, modpack.to_string().into()),
    };
    let form = cx.new(|cx| NoteForm::new(modpack, item, window, cx));
    let (shown, asked, wrong) = (form.clone(), form.clone(), form.clone());
    let opened = form.clone();
    Ask::new(t_with("noteOf", &[("name", &name)]), t("save"))
        .notes(move |cx| wrong.read(cx).warning().into_iter().collect())
        .open_form(
            move |_, _| shown.clone(),
            move |cx| asked.read(cx).ready(),
            move |dialog, window, cx| form.update(cx, |form, cx| form.save(dialog, window, cx)),
            window,
            cx,
        );
    opened
}

#[cfg(test)]
mod tests;
