//! What the pages that show one modpack share: the bar over its mods, where
//! they say the pack is and when it was synced, and what they say of one whose
//! manifest can't be read. Also the fields of the forms that make one.

use chrono::{DateTime, Local, Utc};
use gpui::{
    App, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::models::{InstalledMod, LocalModpack, ModLoader};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    pages::content_words::counts,
    theme::{self, Tone},
    widgets::{self, Button, Choice, Inside, Picker},
};

/// The button back to the list was pressed.
pub struct Back;

/// What the page is about isn't there any more.
pub struct Gone;

/// That button, called `label` in the locales.
pub fn back_button<V: EventEmitter<Back>>(label: &'static str, cx: &mut Context<V>) -> Button {
    let size = widgets::Round::Toolbar;
    widgets::round_button("back", Tone::Control, MdIcon::ArrowBack, size, cx)
        .debug_selector(|| "back".into())
        .accessibility_label(t(label))
        .tooltip(t(label))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)))
}

/// "Fabric · 1.21.1 · 3 mods", or without its `content` when that can't be read.
pub fn facts(loader: ModLoader, version: &str, content: Option<&[InstalledMod]>) -> String {
    let mut line = format!("{loader} · {version}");
    if let Some(content) = content {
        line.push_str(" · ");
        line.push_str(&counts(content));
    }
    line
}

/// [`facts`] of a modpack on this computer.
pub fn local_facts(modpack: &LocalModpack) -> String {
    let content = Some(modpack.mods.as_slice());
    facts(modpack.mod_loader, &modpack.version, content)
}

/// A line that stands back behind a pack's name.
pub fn muted(line: impl IntoElement) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme::palette().text_muted)
        .child(line)
}

/// `control` under its label.
pub fn field(label: SharedString, control: impl IntoElement) -> Div {
    v_flex()
        .min_w_0()
        .child(
            div()
                .pb_1p5()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(label),
        )
        .child(control)
}

/// A text field, called `name` in the tests.
pub fn text_input(name: &'static str, label: SharedString, state: &Entity<InputState>) -> Div {
    div()
        .debug_selector(move || name.into())
        .child(theme::field(
            Input::new(state)
                .aria_label(label)
                .appearance(false)
                .h_10()
                .rounded(theme::radius_pill()),
        ))
}

/// The field in a tab's bar that finds what the tab has, which `name` says, with
/// what empties it once something is typed.
pub fn find_field(
    name: SharedString,
    state: &Entity<InputState>,
    clear: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let p = theme::palette();
    let is_empty = state.read(cx).value().is_empty();
    let input = Input::new(state)
        .appearance(false)
        .aria_label(name)
        .prefix(Icon::new(MdIcon::Search).size_4().text_color(p.text_muted))
        .when(!is_empty, |this| {
            this.suffix(
                widgets::clear_search("clear-find")
                    .debug_selector(|| "clear-find".into())
                    .on_click(move |_, window, cx| clear(window, cx)),
            )
        })
        .h_10()
        .pl_3p5()
        .pr_2()
        .rounded(theme::radius_pill())
        .map(theme::field)
        .text_sm()
        .font_weight(FontWeight::BOLD);
    div().flex_1().flex_basis(rems(11.)).min_w_0().child(input)
}

/// Empties a search field and leaves the cursor in it.
pub fn clear_field(state: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.set_value(String::new(), window, cx);
        state.focus(window, cx);
    });
}

/// The name of a new modpack under its label.
pub fn name_field(name: &Entity<InputState>) -> Div {
    let label = t("name");
    field(label.clone(), text_input("pack-name", label, name))
}

/// Changes the name of a new modpack from `wanted` to one that no modpack has,
/// unless the user already changed it.
pub fn find_free_name(
    name: &Entity<InputState>,
    wanted: String,
    window: &mut Window,
    cx: &mut App,
) {
    let task = Backend::global(cx).run(cx, {
        let wanted = wanted.clone();
        move |host| async move { host.free_pack_name(&wanted) }
    });
    let name = name.downgrade();
    window
        .spawn(cx, async move |cx| {
            let Ok(free) = task.await else { return };
            let _ = name.update_in(cx, |name, window, cx| {
                if name.value() == wanted.as_str() {
                    name.set_value(free, window, cx);
                }
            });
        })
        .detach();
}

/// How much memory the instance gets, while the launcher makes one.
pub fn memory_picker(window: &mut Window, cx: &mut App) -> Option<Picker<Option<u64>>> {
    const GIGABYTES: [u64; 9] = [2, 3, 4, 5, 6, 8, 10, 12, 16];
    crate::launcher::is_shown(cx).then(|| {
        let amounts = GIGABYTES
            .into_iter()
            .map(|amount| Choice::new(format!("{amount} GB"), Some(amount * 1024)));
        let asked = Choice::translated("packMemoryAsked", None);
        let choices = std::iter::once(asked).chain(amounts).collect();
        Picker::new(choices, &None, |_, _| {}, window, cx)
    })
}

/// "Quadrant Sync version: Sat, 09/19/26, 14:11"
pub fn cloud_date(synced_at: DateTime<Utc>) -> SharedString {
    t_with("cloudSyncDate", &[("date", &sync_date(synced_at))])
}

/// "Local version: Sat, 09/19/26, 14:11", once `modpack` was synced.
fn local_date(modpack: &LocalModpack) -> Option<SharedString> {
    let date = sync_date(modpack.synced_at()?);
    Some(t_with("localSyncDate", &[("date", &date)]))
}

/// When `modpack` was synced, and its copy in Quadrant Sync at `in_sync`, in one
/// line.
pub fn sync_dates(modpack: &LocalModpack, in_sync: Option<DateTime<Utc>>) -> Option<SharedString> {
    let dates = [local_date(modpack), in_sync.map(cloud_date)];
    let dates: Vec<_> = dates.into_iter().flatten().collect();
    (!dates.is_empty()).then(|| dates.join(" · ").into())
}

/// "Sat, 09/19/26, 14:11", on this computer's clock.
fn sync_date(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%a, %D, %H:%M").to_string()
}

/// The badges over a pack's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Applied,
    Local,
    Cloud,
    Synced,
}

impl Badge {
    pub fn element(self) -> Div {
        let p = theme::palette();
        let (name, label, icon, fill, text) = match self {
            Self::Applied => {
                let done = Tone::Done.colors();
                let label = t("applied");
                ("applied", label, MdIcon::Check, done.fill, done.label)
            }
            Self::Local => {
                let (fill, label) = (p.control, t("badgeLocal"));
                ("local", label, MdIcon::Computer, fill, p.text)
            }
            Self::Cloud => {
                let (fill, text) = (p.cloud_badge_fill, p.cloud_badge_text);
                ("cloud", t("badgeCloud"), MdIcon::Cloud, fill, text)
            }
            Self::Synced => {
                return widgets::synced_badge(t("badgeSynced"))
                    .debug_selector(|| "badge-synced".into());
            }
        };
        widgets::badge(label, Some(icon), fill, text).debug_selector(|| format!("badge-{name}"))
    }
}

/// What a pack's header says of it, and the card of the applied one: badges,
/// the name as a heading, then the `facts` and `lines` in small type.
pub fn about(
    name: &str,
    facts: String,
    badges: impl IntoIterator<Item = Div>,
    lines: impl IntoIterator<Item = SharedString>,
) -> Div {
    let mut badges = badges.into_iter().peekable();
    let badges = badges
        .peek()
        .is_some()
        .then(|| h_flex().flex_wrap().gap_2().children(badges));
    v_flex()
        .gap_1()
        .children(badges)
        .child(
            widgets::heading(name.to_string())
                .text_2xl()
                .font_weight(FontWeight::EXTRA_BOLD),
        )
        .child(muted(facts))
        .children(lines.into_iter().map(muted))
}

/// The bar over a pack's mods: the way back, what `about` says of the pack, and
/// its actions at the right. Where they don't fit beside the text they move
/// below it.
pub fn header_bar(
    back: Option<Button>,
    about: impl IntoElement,
    actions: impl IntoIterator<Item = impl IntoElement>,
) -> Div {
    let pack = h_flex()
        .flex_1()
        .flex_basis(rems(18.))
        .min_w_0()
        .gap_4()
        .children(back)
        .child(div().flex_1().min_w_0().child(about));
    let actions = h_flex().min_w_0().flex_wrap().gap_2().children(actions);
    v_flex().mt_2().p_5().map(over_the_mods).child(
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_x_4()
            .gap_y_3()
            .child(pack)
            .child(actions),
    )
}

/// The panel of what stands over a pack's mods, as wide as the one they are on.
pub fn over_the_mods(panel: Div) -> Div {
    theme::card(panel)
        .ml_2()
        .mr_4()
        .mb_4()
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
}

/// Whether the pages may offer to update, identify, share or sync `modpack`.
/// The host refuses all of them for a pack whose `modConfigV2.json` doesn't
/// parse; applying, exporting and deleting it still work.
pub fn changeable(modpack: &LocalModpack) -> bool {
    modpack.manifest_error.is_none()
}

/// Why a pack whose `modConfigV2.json` doesn't parse can't be changed or
/// synced.
pub fn unreadable_notice(modpack: &LocalModpack) -> Option<Div> {
    let error = modpack.manifest_error.as_deref()?;
    let note = widgets::note(t_with("modpackUnreadable", &[("error", error)]));
    Some(note.debug_selector(|| "pack-unreadable".into()))
}

/// `notes` across the bottom of a [`header_bar`].
pub fn header_notes(notes: impl IntoIterator<Item = Div>) -> Option<Div> {
    let strip = widgets::strip_below(notes, Inside::all(1.25), theme::radius_card())?;
    Some(strip.mt_5())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_with_an_unreadable_manifest_is_shown_as_broken() {
        let mut modpack = crate::pages::search::logic::tests::modpack(
            "Pack",
            "1.21.1",
            quadrant_core::models::ModLoader::Fabric,
        );
        assert!(changeable(&modpack));
        assert!(unreadable_notice(&modpack).is_none());
        modpack.manifest_error = Some("expected value at line 1".into());
        assert!(!changeable(&modpack));
        assert!(unreadable_notice(&modpack).is_some());
    }

    #[test]
    fn facts_count_the_mods_that_can_be_read() {
        let line = |mods| facts(ModLoader::Fabric, "1.21.1", mods);
        assert_eq!(line(Some(&[])), "Fabric · 1.21.1 · 0 mods");
        assert_eq!(line(None), "Fabric · 1.21.1");
    }

    /// The header's bar in a real gpui window, with the actions a pack with
    /// unknown mods has for an account that may upload them.
    #[cfg(target_os = "linux")]
    mod header {
        use gpui::{Bounds, Pixels, Render, Window, px, size};
        use quadrant_core::models::ModSource;

        use super::super::*;

        const ACTIONS: [(&str, &str); 3] = [
            ("update", "update"),
            ("identify", "identifyUnknownMods"),
            ("upload", "uploadUnknownMods"),
        ];

        struct Header;

        impl EventEmitter<Back> for Header {}

        impl Render for Header {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let entry =
                    InstalledMod::minimal(String::new(), ModSource::Modrinth, String::new());
                let mods = vec![entry; 128];
                let about = about(
                    "A Modpack With A Rather Long Name",
                    facts(ModLoader::NeoForge, "1.21.1", Some(&mods)),
                    [Badge::Applied, Badge::Local, Badge::Synced].map(Badge::element),
                    [cloud_date(DateTime::UNIX_EPOCH)],
                );
                let actions = ACTIONS.map(|(id, label)| {
                    widgets::pill_button(id, Tone::Control, t(label), None, cx)
                        .debug_selector(|| id.into())
                });
                // The root fills the window; the bar inside keeps its own height.
                div().child(
                    header_bar(
                        Some(back_button("backToModpacks", cx)),
                        about.debug_selector(|| "about".into()),
                        actions,
                    )
                    .debug_selector(|| "header".into()),
                )
            }
        }

        fn drawn(width: Pixels) -> impl FnMut(&'static str) -> Bounds<Pixels> {
            let dir = tempfile::tempdir().unwrap();
            let mut cx = crate::test_app::with_real_text();
            let (_, mut cx) = crate::test_app::open(dir.path(), &mut cx, |_, _| Header);
            cx.simulate_resize(size(width, px(500.)));
            cx.run_until_parked();
            move |selector| {
                let _ = &dir;
                cx.debug_bounds(selector).expect(selector)
            }
        }

        #[test]
        fn everything_stays_inside_it() {
            crate::test_app::at_every_size(|locale, width| {
                let mut bounds = drawn(width);
                let header = bounds("header");
                assert!(header.right() <= width, "{locale:?}: {header:?}");
                for part in ["back", "about", "update", "identify", "upload"] {
                    let part = bounds(part);
                    assert!(
                        header.left() <= part.left()
                            && part.right() <= header.right()
                            && part.bottom() <= header.bottom(),
                        "{locale:?} {width}: {part:?} leaves {header:?}"
                    );
                }
            });
        }

        #[test]
        fn the_actions_end_a_wide_one_and_go_below_in_a_narrow_one() {
            let mut wide = drawn(px(1500.));
            let (header, about, last) = (wide("header"), wide("about"), wide("upload"));
            assert!(header.right() - last.right() < px(22.), "{last:?}");
            assert!(last.top() < about.bottom());
            let mut narrow = drawn(px(732.));
            assert!(narrow("update").top() >= narrow("about").bottom());
        }
    }
}
