//! The note of a modpack, written right on the page. Nobody presses Save: it is
//! kept a moment after the last key, and at once when the field is left or the
//! app ends. What can't be kept, because it is too long or the disk is full,
//! stays typed wherever the user goes ([`Unsaved`]) and is said to be unsaved.
//!
//! Something else can write the note too: its dialog, another window, a sync. The
//! field then shows that. While something typed isn't kept yet, the host's
//! `save_note` brings the two together, and the field shows what came of it.
//! What was saved last is what the next save starts from.

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    v_flex,
};
use quadrant_core::models::Note;

use crate::{
    backend::Backend,
    i18n::{describe, t, t_with},
    loadable::{Loadable, Reload},
    local_packs::LocalPacks,
    ops::{Ended, InFlight},
    pages::{modpacks::op::Op, notes},
    snackbar::{self, SnackbarKind},
    theme, widgets,
};

/// After the last key.
pub const PAUSE: Duration = Duration::from_millis(600);

/// The editors with something that isn't kept yet, which have to outlive their
/// page.
#[derive(Default)]
struct Unsaved(Vec<Entity<NoteEditor>>);

impl Global for Unsaved {}

/// `kept`, which is what came of saving `written`, with what was `typed` instead
/// of that since then.
fn with_more(written: &str, kept: &str, typed: &str) -> String {
    match kept.split_once(written) {
        Some((before, after)) if !written.is_empty() => format!("{before}{typed}{after}"),
        // Everything was deleted here and something was written elsewhere.
        _ if kept.is_empty() => typed.to_string(),
        _ => format!("{kept}\n\n{typed}"),
    }
}

enum Saving {
    Rests,
    /// For the user to type on.
    Waits {
        _pause: Task<()>,
    },
    /// With the text that is written now.
    Runs(String),
    Failed(SharedString),
}

/// What isn't kept yet of the note of `from` is that of `to` from now on. A page
/// calls this before it follows its modpack to the new name.
pub fn renamed(from: &str, to: &str, cx: &mut App) {
    let unsaved = cx.default_global::<Unsaved>().0.clone();
    for editor in unsaved {
        editor.update(cx, |editor, cx| {
            if editor.modpack == from {
                editor.rename(to, cx);
            }
        });
    }
}

pub struct NoteEditor {
    modpack: String,
    text: Entity<TextareaState>,
    /// The note as it is kept, as far as this knows.
    kept: String,
    saving: Saving,
    has_saved: bool,
    looking: Reload,
    /// Whether the user sees what it says.
    is_shown: bool,
    /// What the user was told after they left, which is said once.
    told: Option<SharedString>,
    /// Whether the modpack was among those on this computer, and so is gone if
    /// it isn't any more.
    seen: bool,
    /// The modpack isn't there any more, nor is the note.
    is_gone: bool,
    window: AnyWindowHandle,
}

impl NoteEditor {
    /// The editor for the note of `modpack`, with what couldn't be kept when its
    /// page was last left.
    pub fn of(modpack: &str, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let unsaved = cx.default_global::<Unsaved>().0.clone();
        let known = unsaved
            .into_iter()
            .find(|editor| editor.read(cx).modpack == modpack);
        known.unwrap_or_else(|| cx.new(|cx| Self::new(modpack, window, cx)))
    }

    fn new(modpack: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let packs = LocalPacks::global(cx);
        let pack = packs.read(cx).named(modpack);
        let seen = pack.is_some();
        let kept = pack
            .map(|pack| pack.notes.pack.text.clone())
            .unwrap_or_default();
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .placeholder(t("notePlaceholder"))
                .default_value(kept.clone())
        });
        cx.subscribe(&text, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.typed_on(cx),
            InputEvent::Blur => this.save(cx),
            _ => {}
        })
        .detach();
        cx.observe(&packs, |this, packs, cx| {
            let packs = packs.read(cx);
            if let Some(pack) = packs.named(&this.modpack) {
                this.seen = true;
                this.is_gone = false;
                if pack.notes.pack.text != this.kept {
                    this.look(cx);
                }
            } else if this.seen && matches!(packs.packs(), Loadable::Ready(_)) {
                this.miss(cx);
            }
        })
        .detach();
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            this.follow(ended, cx)
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            let kept = this.keep(cx);
            async move {
                if let Some(kept) = kept {
                    let _ = kept.await;
                }
            }
        })
        .detach();
        Self {
            modpack: modpack.to_string(),
            text,
            kept,
            saving: Saving::Rests,
            has_saved: false,
            looking: Reload::default(),
            is_shown: false,
            told: None,
            seen,
            is_gone: false,
            window: window.window_handle(),
        }
    }

    /// What is typed as it would be kept, unless it is too long for that.
    fn typed(&self, cx: &App) -> Option<String> {
        let note = |text: String| Note {
            text,
            tags: Vec::new(),
        };
        let typed = note(self.text.read(cx).value().to_string());
        let cleaned = typed.cleaned_after(&note(self.kept.clone()));
        Some(cleaned.ok()?.text)
    }

    fn is_kept(&self, cx: &App) -> bool {
        self.typed(cx).as_ref() == Some(&self.kept)
    }

    fn typed_on(&mut self, cx: &mut Context<Self>) {
        self.told = None;
        if !matches!(self.saving, Saving::Runs(_)) {
            self.saving = match self.typed(cx) {
                Some(text) if text != self.kept => Saving::Waits {
                    _pause: cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(PAUSE).await;
                        let _ = this.update(cx, |this, cx| this.save(cx));
                    }),
                },
                _ => Saving::Rests,
            };
        }
        self.hold(cx);
        cx.notify();
    }

    /// Stays as long as it has something that isn't kept.
    fn hold(&self, cx: &mut Context<Self>) {
        let this = cx.entity();
        let holds = !self.is_gone && !self.is_kept(cx);
        let unsaved = &mut cx.default_global::<Unsaved>().0;
        unsaved.retain(|other| *other != this);
        if holds {
            unsaved.push(this);
        }
    }

    /// Writes what is typed, unless it is kept already or can't be. Gives what the
    /// note is then, with what something else wrote meanwhile.
    fn keep(&self, cx: &Context<Self>) -> Option<Task<anyhow::Result<String>>> {
        let written = self.typed(cx).filter(|new| *new != self.kept)?;
        if self.is_gone {
            return None;
        }
        let before = self.kept.clone();
        // The end of the app doesn't wait for that one to say that it is done.
        let running = match &self.saving {
            Saving::Runs(text) => Some(text.clone()),
            _ => None,
        };
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let save = |before: String, after: String| {
                let [before, after] = [before, after].map(|text| Note {
                    text,
                    tags: Vec::new(),
                });
                let note = host.save_note(&modpack, None, &before, &after)?;
                anyhow::Ok(note.text)
            };
            let Some(running) = running else {
                return save(before, written);
            };
            // Does nothing to a note that has it already.
            let now = save(before, running.clone())?;
            let written = with_more(&running, &now, &written);
            save(now, written)
        });
        Some(task)
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        let is_renamed = InFlight::<Op>::is_any(
            cx,
            |op| matches!(op, Op::Update { from, .. } if *from == self.modpack),
        );
        // It goes on once that is through.
        if is_renamed || matches!(self.saving, Saving::Runs(_)) {
            return;
        }
        let (Some(task), Some(new)) = (self.keep(cx), self.typed(cx)) else {
            return;
        };
        self.saving = Saving::Runs(new.clone());
        cx.notify();
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.saved(new, result, window, cx))
            });
        })
        .detach();
    }

    fn saved(
        &mut self,
        new: String,
        result: anyhow::Result<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving = Saving::Rests;
        match result {
            Ok(kept) => {
                if kept != new {
                    self.show_with_more(&new, &kept, window, cx);
                }
                self.kept = kept;
                self.has_saved = true;
                LocalPacks::changed(cx);
                // More may have been typed.
                if !self.is_kept(cx) {
                    self.typed_on(cx);
                }
            }
            Err(error) => {
                self.saving = Saving::Failed(describe(error));
                if !self.is_shown {
                    self.warn(cx);
                }
            }
        }
        self.hold(cx);
        cx.notify();
    }

    /// Asks what the note is now. What [`LocalPacks`] has can be from before this
    /// wrote it.
    fn look(&mut self, cx: &mut Context<Self>) {
        if matches!(self.saving, Saving::Runs(_)) || !self.looking.ask() {
            return;
        }
        let (name, known, window) = (self.modpack.clone(), self.kept.clone(), self.window);
        let task = Backend::global(cx).run(cx, |host| async move {
            Ok(host.get_modpack(&name).await?.notes.pack.text)
        });
        self.looking.start(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    let again = this.looking.landed();
                    if this.kept != known || matches!(this.saving, Saving::Runs(_)) {
                        // It is read again after that.
                        return;
                    }
                    if let Ok(text) = found
                        && text != this.kept
                        && this.is_kept(cx)
                    {
                        this.kept.clone_from(&text);
                        this.show(text, window, cx);
                    }
                    if again {
                        this.look(cx);
                    }
                })
            });
        }));
    }

    /// Shows what the note became as `written` was saved, without what was typed
    /// since then being lost.
    fn show_with_more(
        &mut self,
        written: &str,
        kept: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = self.text.read(cx).value();
        let shown = match typed.trim() == written {
            true => kept.to_string(),
            false => with_more(written, kept, &typed),
        };
        self.show(shown, window, cx);
    }

    fn show(&mut self, shown: String, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |text, cx| {
            let typed = text.value();
            let place = shown.find(typed.trim_end()).filter(|_| !typed.is_empty());
            let cursor = place.map(|place| (place + text.cursor()).min(shown.len()));
            text.set_value(shown, window, cx);
            if let Some(cursor) = cursor {
                text.set_selected_range(cursor..cursor, cx);
            }
        });
        cx.notify();
    }

    fn follow(&mut self, ended: &Ended<Op>, cx: &mut Context<Self>) {
        match &ended.op {
            Op::Update { from, to } if *from == self.modpack => match ended.result {
                Ok(_) => self.rename(&to.name, cx),
                Err(_) => self.save(cx),
            },
            Op::Delete(name) if *name == self.modpack && ended.result.is_ok() => {
                self.is_gone = true;
                self.hold(cx);
            }
            _ => {}
        }
    }

    fn rename(&mut self, to: &str, cx: &mut Context<Self>) {
        if self.modpack != to {
            self.modpack = to.to_string();
            self.seen = false;
        }
        self.save(cx);
    }

    /// The modpacks were read, and this one isn't there. Another one that gets
    /// its name mustn't get what is typed here.
    fn miss(&mut self, cx: &mut Context<Self>) {
        let is_renamed = InFlight::<Op>::is_any(
            cx,
            |op| matches!(op, Op::Update { from, .. } if *from == self.modpack),
        );
        if self.is_gone || is_renamed {
            return;
        }
        let is_deleted = InFlight::<Op>::is_any(
            cx,
            |op| matches!(op, Op::Delete(name) if *name == self.modpack),
        );
        if !is_deleted && !self.is_kept(cx) {
            let text = t_with("noteModpackGone", &[("name", &self.modpack)]);
            snackbar::show(cx, SnackbarKind::Error, text);
        }
        self.is_gone = true;
        self.hold(cx);
    }

    pub fn shown(&mut self) {
        self.is_shown = true;
    }

    /// The page was left. What can't be kept is said, since the field isn't seen
    /// any more.
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.is_shown) {
            return;
        }
        self.save(cx);
        self.warn(cx);
    }

    fn warn(&mut self, cx: &mut Context<Self>) {
        let why = self.problem(cx).filter(|_| !self.is_gone);
        if let Some(why) = why
            && self.told.as_ref() != Some(&why)
        {
            let text = t_with("noteNotSaved", &[("name", &self.modpack), ("error", &why)]);
            snackbar::show(cx, SnackbarKind::Error, text);
            self.told = Some(why);
        }
    }

    /// Why what is typed isn't kept.
    fn problem(&self, cx: &App) -> Option<SharedString> {
        match (self.typed(cx), &self.saving) {
            (None, _) => Some(t("errorNoteTooLong")),
            (Some(_), Saving::Failed(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// Whether the note is only on this computer although it is synced.
    pub fn is_too_long_to_sync(&self) -> bool {
        let note = Note {
            text: self.kept.clone(),
            tags: Vec::new(),
        };
        note.is_too_long_to_sync()
    }

    #[cfg(test)]
    pub fn text(&self, cx: &App) -> SharedString {
        self.text.read(cx).value()
    }

    /// The field as another computer's text and the one that is typed meet in it.
    #[cfg(feature = "screenshot")]
    pub fn type_in(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.text
            .update(cx, |typed, cx| typed.set_value(text, window, cx));
        self.typed_on(cx);
    }
}

impl Render for NoteEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let length = self.text.read(cx).value().trim().chars().count();
        let field = theme::field(
            Textarea::new(&self.text)
                .aria_label(t("note"))
                .appearance(false)
                .rounded(theme::radius_tile()),
        )
        .py_2();
        let problem = self.problem(cx);
        let (name, says) = match (&problem, &self.saving) {
            (Some(why), _) => ("note-unsaved", t_with("noteUnsaved", &[("error", why)])),
            (None, Saving::Waits { .. } | Saving::Runs(_)) => ("note-saving", t("noteSaving")),
            (None, _) if self.has_saved => ("note-saved", t("noteSaved")),
            (None, _) => ("note-saves", t("noteSaves")),
        };
        let says = div()
            .debug_selector(|| name.into())
            .flex_1()
            .min_w_0()
            .text_xs()
            .text_color(match problem {
                Some(_) => p.text_danger,
                None => p.text_muted,
            })
            .child(says);
        let retry = matches!(self.saving, Saving::Failed(_)).then(|| {
            widgets::try_again("note-retry", cx)
                .debug_selector(|| "note-retry".into())
                .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
        });
        v_flex()
            .gap_1()
            .child(div().debug_selector(|| "note-text".into()).child(field))
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(says)
                    .child(notes::count(length)),
            )
            .children(retry.map(|retry| h_flex().child(retry)))
    }
}

#[cfg(test)]
mod tests {
    use super::with_more;

    #[test]
    fn what_was_typed_during_a_save_goes_where_the_saved_text_is() {
        assert_eq!(with_more("One", "One", "One two"), "One two");
        assert_eq!(
            with_more("One", "Theirs\n\nOne", "One two"),
            "Theirs\n\nOne two"
        );
        assert_eq!(with_more("", "Theirs", "New"), "Theirs\n\nNew");
        assert_eq!(with_more("", "", "New"), "New");
    }
}
