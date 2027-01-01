//! The tags of a modpack, each of which can be taken away, and the field for one
//! more. Every change is kept at once.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use quadrant_core::models::{Note, each_tag};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    pages::{notes, pack_ui::text_input},
    theme::{self, Colors, Tone},
    widgets,
};

/// How many of the tags that others have are offered.
const OFFERED: usize = 8;

pub struct TagEditor {
    modpack: String,
    /// The field for another tag, while there is one.
    typing: Option<Entity<InputState>>,
    /// Why the last change couldn't be made.
    problem: Option<SharedString>,
    /// What was typed as that was said.
    refused: Option<SharedString>,
    /// Of the button that opens the field, which the focus goes back to.
    add: FocusHandle,
}

impl TagEditor {
    pub fn new(modpack: String, cx: &mut Context<Self>) -> Self {
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |_, _, cx| cx.notify()).detach();
        Self {
            modpack,
            typing: None,
            problem: None,
            refused: None,
            add: cx.focus_handle(),
        }
    }

    fn tags(&self, cx: &mut App) -> Vec<String> {
        let packs = LocalPacks::global(cx);
        let pack = packs.read(cx).named(&self.modpack);
        pack.map(|pack| pack.notes.pack.tags.clone())
            .unwrap_or_default()
    }

    fn change(&mut self, change: impl FnOnce(&mut Note) + Send + 'static, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.change_note(&modpack, None, change)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                LocalPacks::changed(cx);
                this.problem = result.err().map(describe);
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the field for another tag.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typing = cx.new(|cx| InputState::new(window, cx).placeholder(t("addTagPlaceholder")));
        cx.subscribe_in(
            &typing,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                // Enter changes nothing and says so too.
                InputEvent::Change if this.refused.as_ref() == Some(&input.read(cx).value()) => {}
                InputEvent::Change => {
                    this.refused = None;
                    this.problem = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if input.read(cx).value().trim().is_empty() {
                        this.close(window, cx);
                    } else {
                        this.add_typed(window, cx);
                    }
                }
                // The window lost it, and it comes back with the window.
                InputEvent::Blur if input.read(cx).focus_handle(cx).is_focused(window) => {}
                InputEvent::Blur => {
                    if this.add_typed(window, cx) {
                        this.typing = None;
                        cx.notify();
                    }
                }
                InputEvent::Focus => {}
            },
        )
        .detach();
        typing.update(cx, |typing, cx| typing.focus(window, cx));
        self.typing = Some(typing);
        self.refused = None;
        self.problem = None;
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typing = None;
        self.problem = None;
        window.focus(&self.add, cx);
        cx.notify();
    }

    /// Adds what is typed, or says why it can't be a tag.
    fn add_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(typing) = self.typing.clone() else {
            return false;
        };
        let typed = typing.read(cx).value();
        let is_added = self.add_tag(typed.to_string(), window, cx);
        if !is_added {
            self.refused = Some(typed);
        }
        is_added
    }

    fn add_tag(&mut self, tag: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let before = Note {
            text: String::new(),
            tags: self.tags(cx),
        };
        let added = vec![tag];
        let mut after = before.clone();
        after.add_tags(&added);
        match after.cleaned_after(&before) {
            Ok(after) => {
                if after != before {
                    self.change(move |note| note.add_tags(&added), cx);
                }
                if let Some(typing) = &self.typing {
                    typing.update(cx, |typing, cx| typing.set_value("", window, cx));
                }
                true
            }
            Err(why) => {
                self.problem = Some(describe(why));
                cx.notify();
                false
            }
        }
    }

    fn chip(&self, tag: &str, cx: &mut Context<Self>) -> Div {
        let p = theme::palette();
        let (id, selector) = (format!("remove-tag:{tag}"), format!("remove-tag-{tag}"));
        let label = t_with("removeTag", &[("tag", tag)]);
        let removed = tag.to_string();
        let colors = Colors::new(p.control, p.control_hover, p.text_soft);
        let remove = widgets::colored(SharedString::from(id), colors, cx)
            .debug_selector(move || selector)
            .flex_none()
            .size_6()
            .p_0()
            .child(Icon::new(MdIcon::Close).size_3p5())
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if matches!(event, ClickEvent::Keyboard(_)) {
                    // Its button goes, and the keyboard would start at the top.
                    window.focus(&this.add, cx);
                }
                let removed = vec![removed.clone()];
                this.change(move |note| note.remove_tags(&removed), cx);
            }));
        h_flex()
            .max_w_full()
            .h_8()
            .pl_3()
            .pr_1()
            .gap_1()
            .rounded(theme::radius_pill())
            .bg(p.control)
            .text_color(p.text)
            .child(div().min_w_0().truncate().text_sm().child(tag.to_string()))
            .child(remove)
    }

    /// The tags of other modpacks that this one hasn't, and that go with what is
    /// typed.
    fn offers(&self, own: &[String], cx: &mut Context<Self>) -> Option<Div> {
        let typed = self.typing.as_ref()?.read(cx).value().trim().to_lowercase();
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx);
        let own = Note {
            text: String::new(),
            tags: own.to_vec(),
        };
        let all = each_tag(packs.listed().flat_map(|pack| &pack.notes.pack.tags));
        let fits = |tag: &String| !own.has_tag(tag) && tag.to_lowercase().contains(&typed);
        let offered: Vec<_> = all.into_iter().filter(fits).take(OFFERED).collect();
        let this = cx.weak_entity();
        let add: notes::Find = Rc::new(move |tag, window, cx| {
            let _ = this.update(cx, |this, cx| this.add_tag(tag.to_string(), window, cx));
        });
        let offered = notes::offered(&offered, &add, cx)?;
        Some(offered.debug_selector(|| "offered-tags".into()))
    }
}

impl Render for TagEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tags = self.tags(cx);
        let is_full = tags.len() >= Note::MAX_TAGS;
        let last = match &self.typing {
            Some(typing) => text_input("tag-field", t("addTag"), typing)
                .w(rems(12.))
                .max_w_full()
                .into_any_element(),
            None => widgets::filled("add-tag", Tone::Control, cx)
                .debug_selector(|| "add-tag".into())
                .keep_focus(&self.add)
                .h_8()
                .px_3()
                .gap_1()
                .text_sm()
                .child(Icon::new(MdIcon::Add).size_4())
                .child(t("addTag"))
                .when(is_full, |this| this.tooltip(t("errorTooManyTags")))
                .map(widgets::disabled_when(is_full))
                .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))
                .into_any_element(),
        };
        let chips: Vec<_> = tags.iter().map(|tag| self.chip(tag, cx)).collect();
        let row = h_flex().flex_wrap().gap_2().children(chips).child(last);
        let problem = self
            .problem
            .clone()
            .map(|problem| widgets::note_of_names(problem).debug_selector(|| "wrong-tag".into()));
        v_flex()
            .gap_2()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.typing.is_some() {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(row)
            .children(self.offers(&tags, cx))
            .children(problem)
    }
}
