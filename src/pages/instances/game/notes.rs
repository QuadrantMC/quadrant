//! What the user should know of the chosen loader.

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{launcher::instance::LoaderVersion, models::ModLoader};

use super::GameForm;
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    loadable::Loadable,
    pages::instances::ui,
    theme::Tone,
    web, widgets,
};

const FORGE_SITE: &str = "https://files.minecraftforge.net/";
/// Where Forge's own installer sends those who want to support it.
const FORGE_SUPPORT: &str = "https://www.patreon.com/LexManos";

impl GameForm {
    pub(super) fn render_notes(&self, cx: &App) -> impl IntoIterator<Item = AnyElement> {
        let loader = self.game.loader.as_ref();
        let meant = self.meant();
        let name = loader.map(|loader| loader.kind.to_string());
        let name = name.unwrap_or_default();
        let version = &self.game.minecraft_version;
        let status = match &self.loaders {
            Loadable::Loading => Some(ui::hint(t("loadingLoaders"))),
            Loadable::Ready(_) if self.is_missing() => {
                let values = [("loader", name.as_str()), ("version", version.as_str())];
                Some(ui::problem(t_with("loaderHasNoVersion", &values)))
            }
            _ => self.answer().and_then(|answer| {
                let error = answer.as_ref().err()?;
                Some(ui::problem(t_with(
                    "versionsFailed",
                    &[("error", error.as_ref())],
                )))
            }),
        };
        let status = status.map(|status| status.debug_selector(|| "loader-status".into()));
        let follows =
            loader.is_some_and(|loader| !matches!(loader.version, LoaderVersion::Exact { .. }));
        let updated = meant.filter(|_| follows).map(|meant| {
            let values = [("loader", name.as_str()), ("version", &meant.version)];
            ui::hint(t_with("loaderKeptUpToDate", &values))
        });
        let beta = meant.filter(|meant| !meant.stable).map(|meant| {
            let values = [("loader", name.as_str()), ("version", &meant.version)];
            div()
                .debug_selector(|| "loader-beta".into())
                .child(widgets::warning_note(t_with("loaderIsBeta", &values)))
        });
        let forge = loader
            .is_some_and(|loader| loader.kind == ModLoader::Forge)
            .then(|| forge_links(cx));
        [
            status.map(IntoElement::into_any_element),
            updated.map(IntoElement::into_any_element),
            beta.map(IntoElement::into_any_element),
            forge.map(IntoElement::into_any_element),
        ]
        .into_iter()
        .flatten()
    }
}

/// Forge lives from its site, which an automatic install never shows.
fn forge_links(cx: &App) -> impl IntoElement + use<> {
    let link = |id: &'static str, label, address: &'static str| {
        let icon = Some(MdIcon::OpenInNew);
        widgets::small_pill_button(id, Tone::Control, t(label), icon, cx)
            .debug_selector(move || id.into())
            .on_click(move |_, _, cx| web::open_external(address, cx))
    };
    v_flex()
        .gap_2()
        .child(ui::hint(t("forgeSupportText")))
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(link("forge-site", "forgeSite", FORGE_SITE))
                .child(link("forge-support", "forgeSupport", FORGE_SUPPORT)),
        )
}
