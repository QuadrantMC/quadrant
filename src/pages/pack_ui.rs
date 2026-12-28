//! What the pages that show one modpack share: the bar over its mods, where
//! they say the pack is and when it was synced, and what they say of one whose
//! manifest can't be read.

use chrono::{DateTime, Local, Utc};
use gpui::{
    Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, div,
};
use gpui_component::{button::Button, h_flex, v_flex};
use quadrant_core::models::{LocalModpack, ModLoader};

use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    theme::{self, Tone},
    widgets,
};

/// The button back from a pack's mods was pressed.
pub struct Back;

pub fn back_button<V: EventEmitter<Back>>(cx: &mut Context<V>) -> Button {
    widgets::cancel_button("back", t("cancel"), cx)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)))
}

/// "Alpha | Fabric | 1.21.1 | 3 Mod(s)"
pub fn summary(name: &str, mod_loader: ModLoader, version: &str, mods: usize) -> String {
    let count = t_with("modCount", &[("amount", &mods.to_string())]);
    format!("{name} | {mod_loader} | {version} | {count}")
}

/// "Quadrant Sync version: Saturday, 09/19/26, 14:11"
pub fn cloud_date(synced_at: DateTime<Utc>) -> SharedString {
    t_with("cloudSyncDate", &[("date", &sync_date(synced_at))])
}

/// "Local version: Saturday, 09/19/26, 14:11", once `modpack` was synced.
pub fn local_date(modpack: &LocalModpack) -> Option<SharedString> {
    let date = sync_date(modpack.synced_at()?);
    Some(t_with("localSyncDate", &[("date", &date)]))
}

/// "Saturday, 09/19/26, 14:11", on this computer's clock.
fn sync_date(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%A, %D, %H:%M").to_string()
}

/// The badges a header has under its summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    Applied,
    Local,
    Cloud,
    Synced,
}

impl Badge {
    fn element(self) -> Div {
        let p = theme::palette();
        // The bar has the fill a card's Local badge has.
        let inset = Tone::Inset.colors();
        let (name, label, icon, fill, text) = match self {
            Self::Applied => {
                let done = Tone::Done.colors();
                let label = t("applied");
                ("applied", label, MdIcon::Check, done.fill, done.label)
            }
            Self::Local => {
                let label = t("badgeLocal");
                ("local", label, MdIcon::Computer, inset.fill, inset.label)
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

/// What a header says of its pack: the summary, then where the pack is as
/// badges and `lines`.
pub fn about(
    summary: String,
    badges: impl IntoIterator<Item = Badge>,
    lines: impl IntoIterator<Item = SharedString>,
) -> Div {
    let badges = badges.into_iter().map(Badge::element);
    v_flex()
        .items_center()
        .gap_1()
        .child(summary)
        .child(
            h_flex()
                .flex_wrap()
                .justify_center()
                .gap_2()
                .children(badges),
        )
        .children(lines.into_iter().map(|line| {
            div()
                .text_sm()
                .font_weight(FontWeight::NORMAL)
                .text_color(theme::palette().text_soft)
                .child(line)
        }))
}

/// The bar over a pack's mods: the way back, then what `about` says of the
/// pack and the pack's actions centred in what is left.
pub fn header_bar(
    back: Option<Button>,
    about: impl IntoElement,
    actions: impl IntoIterator<Item = Button>,
) -> Div {
    let row = h_flex().w_full().items_center().children(back).child(
        // A flex item is as wide as its content unless it may be
        // narrower. In a bar too narrow for one line the buttons, which
        // never shrink, move below the summary, and a summary longer
        // than the bar wraps.
        h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .child(div().min_w_0().text_center().child(about))
            .children(actions),
    );
    v_flex()
        .mt_2()
        .mb_5()
        .p_4()
        .rounded(theme::radius_card())
        .bg(theme::palette().control)
        .font_weight(FontWeight::BOLD)
        .child(row)
}

/// Whether the pages may offer to update, identify, share or sync `modpack`.
/// The host refuses all of them for a pack whose `modConfigV2.json` doesn't
/// parse; applying, exporting and deleting it still work.
pub fn changeable(modpack: &LocalModpack) -> bool {
    modpack.manifest_error.is_none()
}

/// Why a pack whose `modConfigV2.json` doesn't parse can't be changed or
/// synced, as a warning box.
pub fn unreadable_notice(modpack: &LocalModpack) -> Option<impl IntoElement + use<>> {
    let error = modpack.manifest_error.as_deref()?;
    Some(widgets::warning_box(t_with(
        "modpackUnreadable",
        &[("error", error)],
    )))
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

    /// The header's bar in a real gpui window, with the actions a pack with
    /// unknown mods has.
    mod header {
        use gpui::{
            App, Bounds, Pixels, Render, TestAppContext, VisualTestContext, Window, px, rems, size,
        };

        use super::super::*;
        use crate::theme::Tone;

        const SUMMARY: &str = "A Modpack With A Long Name | NeoForge | 1.21.1 | 128 Mod(s) \
            | Last synced: Thu, 12/18/26, 09:14";

        /// The labels of the back, update and identify buttons.
        struct Header([&'static str; 3]);

        const ENGLISH: [&str; 3] = ["Cancel", "Update", "Identify unknown mods"];
        /// The longest set a language has.
        const UKRAINIAN: [&str; 3] = ["Відміна", "Оновити", "Визначити невідомі моди"];

        impl Render for Header {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let action = |id: &'static str, label: &'static str, cx: &App| {
                    widgets::pill_button(id, Tone::Neutral, label, None, cx)
                        .debug_selector(|| id.into())
                };
                let [back, update, identify] = self.0;
                // The root fills the window; the bar inside keeps its own height.
                div().child(
                    header_bar(
                        Some(action("back", back, cx)),
                        SUMMARY,
                        [
                            action("update", update, cx),
                            action("identify", identify, cx),
                        ],
                    )
                    .debug_selector(|| "header".into()),
                )
            }
        }

        fn drawn(
            cx: &mut TestAppContext,
            labels: [&'static str; 3],
            width: f32,
        ) -> impl FnMut(&'static str) -> Bounds<Pixels> {
            cx.update(|cx| {
                gpui_component::init(cx);
                theme::install(cx);
            });
            let (_, cx): (_, &mut VisualTestContext) =
                cx.add_window_view(move |_, _| Header(labels));
            cx.simulate_resize(size(px(width), px(300.)));
            cx.run_until_parked();
            move |selector| cx.debug_bounds(selector).expect(selector)
        }

        /// 640px is narrower than the bar gets in the smallest window.
        #[gpui::test]
        fn the_actions_stay_inside_a_narrow_header(cx: &mut TestAppContext) {
            let mut bounds = drawn(cx, UKRAINIAN, 640.);
            let header = bounds("header");
            assert!(header.right() <= px(640.), "{header:?}");
            let [back, update, identify] = ["back", "update", "identify"].map(&mut bounds);
            for action in [back, update, identify] {
                assert!(
                    header.left() <= action.left() && action.right() <= header.right(),
                    "{action:?} leaves {header:?}"
                );
            }
            // They made room by moving below the summary, side by side.
            assert_eq!(update.top(), identify.top());
            assert!(update.right() <= identify.left());
            assert!(update.top() > back.top());
        }

        #[gpui::test]
        fn a_wide_header_keeps_the_summary_on_one_line(cx: &mut TestAppContext) {
            let mut bounds = drawn(cx, ENGLISH, 2000.);
            assert_eq!(
                bounds("header").size.height,
                bounds("update").size.height + rems(2.).to_pixels(px(16.))
            );
        }
    }
}
