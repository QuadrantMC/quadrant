//! What the Search, mod install and current modpack pages share: the mod
//! card and what it is made of.

use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AbsoluteLength, AnyElement, App, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Rems, SharedString, StatefulInteractiveElement as _, Styled,
    StyledImage as _, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, spinner::Spinner, v_flex};
use quadrant_core::{
    models::{InstalledMod, LocalModpack, ModSource, ModType, UniversalModFile},
    providers::{Project, ReleaseType},
    search::SearchResult,
};

use crate::{
    assets::MdIcon,
    i18n::{compact_count, t},
    installs::Running,
    motion::{self, CardId, Entrance},
    pages::mod_grid::CardSlot,
    prefs::Prefs,
    remote_images,
    theme::{self, Colors, Tone},
    widgets::{self, Button, Glow},
};

/// A card-sized box that centers a spinner or an error where content will go.
pub fn waiting(content: AnyElement) -> AnyElement {
    h_flex()
        .w_full()
        .p_4()
        .justify_center()
        .rounded(theme::radius_card())
        .bg(theme::palette().surface)
        .child(content)
        .into_any_element()
}

/// A mod as a page lists it.
#[derive(Clone, Debug)]
pub struct ModCard {
    pub project: Arc<Project>,
    /// The same mod on the other provider, if a search found it there too.
    pub twin: Option<Arc<Project>>,
    pub offer: Offer,
}

impl ModCard {
    pub fn new(project: Project, offer: Offer) -> Self {
        Self {
            project: Arc::new(project),
            twin: None,
            offer,
        }
    }

    /// What a search found, to install.
    pub fn found(result: SearchResult) -> Self {
        Self {
            twin: result.twin.map(Arc::new),
            ..Self::new(result.project, Offer::Install)
        }
    }

    /// The mod's records, one for each provider it is known from.
    pub fn records(&self) -> impl Iterator<Item = &Arc<Project>> {
        std::iter::once(&self.project).chain(&self.twin)
    }

    /// The downloads from all of them.
    fn download_count(&self) -> i64 {
        self.records().map(|record| record.download_count).sum()
    }

    /// A mod as its manifest entry records it, which the card shows until its
    /// provider answers.
    pub fn installed(installed: &InstalledMod, offer: Offer) -> Self {
        Self::new(Project::from(installed), offer)
    }
}

/// What a page offers to do with a mod on it, beside opening its page.
#[derive(Clone, Debug)]
pub enum Offer {
    Nothing,
    /// To install it, unless its author bars other apps from that.
    Install,
    Delete,
    /// To install the newer file an update check found.
    Update(UniversalModFile),
    /// To take it for what an unknown file is, which downloads from here.
    Select {
        download_url: String,
    },
}

/// The main action a card offers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Primary {
    /// Already in the target modpack; opens the install page to reinstall.
    Installed,
    /// Installs the newer file an update check found.
    Update,
    /// Installs straight away into a target the search is for, otherwise opens
    /// the install page.
    Download,
}

/// The buttons a card shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct CardActions {
    pub delete: bool,
    pub primary: Option<Primary>,
    /// Picks this mod as what an unknown file is.
    pub select: bool,
    pub open_web: bool,
}

/// `installed` says the target modpack has the mod; `finished` that it was
/// installed since the card appeared, which retires its download button.
pub fn card_actions(card: &ModCard, installed: bool, finished: bool) -> CardActions {
    let ModCard { project, offer, .. } = card;
    let can_download = project.distributable && project.mod_type != ModType::DataPack;
    let primary = match offer {
        Offer::Install if can_download && installed => Some(Primary::Installed),
        Offer::Install if can_download && !finished => Some(Primary::Download),
        Offer::Update(_) => Some(Primary::Update),
        Offer::Install | Offer::Nothing | Offer::Delete | Offer::Select { .. } => None,
    };
    CardActions {
        delete: matches!(offer, Offer::Delete),
        primary,
        select: matches!(offer, Offer::Select { .. }),
        open_web: !project.url.trim().is_empty(),
    }
}

/// What a press on a card asks its page to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CardPress {
    Delete,
    Primary(Primary),
    Select,
    /// A double click on the card, which opens the install page.
    Open,
}

/// How a card is drawn right now.
#[derive(Clone, Copy, Default)]
pub struct CardStatus {
    pub installed: bool,
    pub finished: bool,
    /// What runs on this card's mod. Other cards stay usable meanwhile, and
    /// a second press on this one is ignored.
    pub running: Option<Running>,
}

pub fn source_label(source: &ModSource) -> SharedString {
    match source {
        ModSource::CurseForge => "CurseForge".into(),
        ModSource::Modrinth => "Modrinth".into(),
        ModSource::Quadrant => t("uploadedModSource"),
        ModSource::Online => SharedString::default(),
    }
}

/// How the pickers of the Search and install pages name a modpack.
pub fn pack_label(modpack: &LocalModpack) -> String {
    let LocalModpack {
        name,
        mod_loader,
        version,
        ..
    } = modpack;
    format!("{name} · {mod_loader} · {version}")
}

/// The translation key of the install page's label for what a project is: its
/// type in lower case.
pub fn type_key(mod_type: &ModType) -> &'static str {
    match mod_type {
        ModType::Mod => "mod",
        ModType::ResourcePack => "resourcepack",
        ModType::ShaderPack => "shaderpack",
        ModType::Modpack => "modpack",
        ModType::DataPack => "datapack",
        ModType::Unknown => "unknown",
    }
}

/// What a card's press runs.
pub type OnCardPress<P> = Rc<dyn Fn(&mut P, CardPress, &ModCard, &mut Window, &mut Context<P>)>;

/// What decides a card's height besides its width: the rows that can wrap
/// (the chips; the buttons and their labels).
/// The name keeps to one line and the description to two.
pub fn card_key(card: &ModCard, status: CardStatus) -> u64 {
    let item = &card.project;
    let mut hasher = DefaultHasher::new();
    item.id.hash(&mut hasher);
    card.download_count().hash(&mut hasher);
    for record in card.records() {
        source_label(&record.source).hash(&mut hasher);
    }
    card_actions(card, status.installed, status.finished).hash(&mut hasher);
    (status.installed, status.running).hash(&mut hasher);
    hasher.finish()
}

/// The [`mod_card`] at `index` where `entrance` puts it, which its install page
/// grows out of and shrinks back into.
pub fn opening_card<P: 'static>(
    index: usize,
    card: &ModCard,
    status: CardStatus,
    slot: Option<CardSlot>,
    on_press: OnCardPress<P>,
    entrance: (&Entrance, usize),
    cx: &mut Context<P>,
) -> AnyElement {
    let (entrance, place) = entrance;
    let placed = mod_card(index, card, status, slot, on_press.clone(), cx);
    let placed = entrance.place(placed, place);
    let id = CardId::of(card.project.id.clone(), cx);
    let flying = || mod_card(index, card, status, None, on_press, cx).into_any_element();
    motion::standing(&id, placed, flying, || {}).into_any_element()
}

/// A mod card: icon, name with its downloads, chips for its providers,
/// description, and its actions on the right of the bottom row.
/// In a grid that keeps its row heights (`slot`), a card and its header
/// take their heights from earlier frames while nothing that decides them
/// changed, so each lays out once.
fn mod_card<P: 'static>(
    index: usize,
    card: &ModCard,
    status: CardStatus,
    slot: Option<CardSlot>,
    on_press: OnCardPress<P>,
    cx: &mut Context<P>,
) -> Glow {
    let item = &card.project;
    let actions = card_actions(card, status.installed, status.finished);
    let press = |what: CardPress| {
        let on_press = on_press.clone();
        let card = card.clone();
        cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            on_press(this, what, &card, window, cx)
        })
    };
    let mut buttons: Vec<AnyElement> = Vec::new();
    if actions.delete {
        buttons.push(
            card_button(
                ("delete", index),
                Tone::Destructive,
                t("delete"),
                working_icon(MdIcon::Delete, status.running == Some(Running::Delete)),
            )
            .on_click(press(CardPress::Delete))
            .into_any_element(),
        );
    }
    if let Some(primary) = actions.primary {
        let (tone, key, icon) = match primary {
            Primary::Installed => (Tone::Neutral, "installed", MdIcon::Check),
            Primary::Update => (Tone::Positive, "update", MdIcon::FileDownload),
            Primary::Download => (Tone::Positive, "download", MdIcon::FileDownload),
        };
        let (label, icon) = match status.running {
            Some(Running::Download(progress)) => (
                format!("{}%", progress.download).into(),
                MdIcon::FileDownload,
            ),
            _ => (t(key), icon),
        };
        let button = card_button(("primary", index), tone, label, button_icon(icon));
        buttons.push(
            button
                .on_click(press(CardPress::Primary(primary)))
                .into_any_element(),
        );
    }
    if actions.select {
        buttons.push(
            card_button(
                ("select", index),
                Tone::Primary,
                t("select"),
                working_icon(MdIcon::Check, status.running == Some(Running::Register)),
            )
            .on_click(press(CardPress::Select))
            .into_any_element(),
        );
    }
    if actions.open_web {
        let url = item.url.clone();
        buttons.push(
            card_icon_button(("open-web", index), MdIcon::OpenInNew, cx)
                .tooltip(t("openInTheWeb"))
                .on_click(move |_, _, cx| crate::web::open_external(&url, cx))
                .into_any_element(),
        );
    }

    let sources: Vec<_> = card
        .records()
        .map(|record| (source_label(&record.source), record.source.clone()))
        .filter(|(label, _)| !label.is_empty())
        .collect();
    // Where a button says so, a chip needn't.
    let says_installed = status.installed && actions.primary != Some(Primary::Installed);
    let downloads = card.download_count();
    let open = press(CardPress::Open);
    let key = slot.as_ref().map(|_| card_key(card, status));
    let sized = |part: u64, element| match (&slot, key) {
        (Some(slot), Some(key)) => slot.heights.apply(slot.part(key, part), true, element),
        _ => element,
    };
    let p = theme::palette();
    let card = v_flex()
        .id(("mod-card", index))
        .debug_selector(|| format!("mod-{}", item.id))
        .size_full()
        .gap_2p5()
        .p_4()
        .rounded(theme::radius_tile())
        .map(theme::card);
    let card = widgets::glow(card, Colors::new(p.card, p.card_hover, p.text))
        .around_buttons()
        .on_click(move |event, window, cx| {
            if event.click_count() == 2 {
                open(event, window, cx);
            }
        })
        .child(sized(
            HEADER,
            h_flex()
                .items_start()
                .gap_3()
                .child(mod_icon(
                    &item.mod_icon_url,
                    &item.name,
                    rems(3.5),
                    Prefs::global(cx).clip_icons,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_base()
                                        .font_weight(FontWeight::BLACK)
                                        .truncate()
                                        .child(item.name.clone()),
                                )
                                // No provider counts an uploaded file's downloads.
                                .when(item.source != ModSource::Quadrant, |this| {
                                    this.child(
                                        h_flex()
                                            .debug_selector(|| format!("mod-downloads-{}", item.id))
                                            .flex_none()
                                            .gap_0p5()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::palette().text_muted)
                                            .child(div().mr_1().child("·"))
                                            .child(Icon::new(MdIcon::Download).size_3p5())
                                            .child(compact_count(downloads)),
                                    )
                                }),
                        )
                        // Wraps rather than spilling out of a narrow card.
                        .child(sized(
                            META,
                            h_flex()
                                .debug_selector(|| format!("mod-chips-{}", item.id))
                                .flex_wrap()
                                .pt_0p5()
                                .pb_1()
                                .gap_1p5()
                                .items_center()
                                .children(
                                    sources
                                        .into_iter()
                                        .map(|(label, source)| source_pill(label, &source)),
                                )
                                .when(says_installed, |this| {
                                    this.child(widgets::badge(
                                        t("installed"),
                                        Some(MdIcon::Check),
                                        theme::palette().modrinth_pill_fill,
                                        theme::palette().modrinth_pill_text,
                                    ))
                                }),
                        ))
                        .child(
                            div()
                                .min_h_9()
                                .text_xs()
                                .line_height(rems(1.15))
                                .text_color(theme::palette().text_muted)
                                .line_clamp(2)
                                .text_ellipsis()
                                .overflow_hidden()
                                .child(item.description.trim().to_string()),
                        ),
                ),
        ))
        .child(
            h_flex()
                .mt_auto()
                .flex_wrap()
                .gap_2()
                .items_center()
                .justify_end()
                .children(buttons),
        );
    match slot {
        Some(slot) => slot.heights.apply(slot.row, slot.first, card),
        None => card,
    }
}

/// The card's top part (icon, name, downloads, chips, description), as a part of
/// [`CardSlot::part`].
const HEADER: u64 = 1;

/// The row of chips under the name, which wraps in a narrow
/// card and is laid out from its content several times over otherwise.
const META: u64 = 2;

/// The source pill on a mod card: orange for CurseForge, sky for a file
/// uploaded to Quadrant, green otherwise.
pub fn source_pill(label: impl Into<SharedString>, source: &ModSource) -> Div {
    let p = theme::palette();
    let (fill, text) = match source {
        ModSource::CurseForge => (p.curseforge_pill_fill, p.curseforge_pill_text),
        ModSource::Quadrant => (p.uploaded_pill_fill, p.uploaded_pill_text),
        ModSource::Modrinth | ModSource::Online => (p.modrinth_pill_fill, p.modrinth_pill_text),
    };
    widgets::badge(label, None, fill, text)
}

fn button_icon(icon: MdIcon) -> AnyElement {
    Icon::new(icon).size_5().into_any_element()
}

/// `icon`, or a spinner in its place while what the button starts runs.
fn working_icon(icon: MdIcon, running: bool) -> AnyElement {
    if !running {
        return button_icon(icon);
    }
    h_flex()
        .size_5()
        .justify_center()
        .child(Spinner::new())
        .into_any_element()
}

/// An `h-8` action on a mod card, the icon after the label.
fn card_button(
    id: impl Into<ElementId>,
    tone: Tone,
    label: impl Into<SharedString>,
    icon: AnyElement,
) -> Glow {
    widgets::filled_light(id, tone, false)
        .h_8()
        .px_5()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(h_flex().gap_1p5().text_xs().child(label.into()).child(icon))
}

/// The round "open in the web" button on a mod card.
fn card_icon_button(id: impl Into<ElementId>, icon: MdIcon, cx: &App) -> Button {
    let p = theme::palette();
    let mut colors = Tone::Neutral.colors();
    // A shade of `text`, so it suits this fill only where `text` does.
    if p.on_neutral == p.text {
        colors.label = p.text_soft;
    }
    widgets::filled(id, colors, cx)
        .size(px(38.))
        // A fixed `w-[38px]`; the button's own rem padding would squeeze
        // the icon out of it at a larger UI scale.
        .p_0()
        .child(Icon::new(icon).size_4())
}

/// Marks a file its author doesn't call finished.
pub fn release_badge(kind: ReleaseType) -> Option<Div> {
    let p = theme::palette();
    let key = match kind {
        ReleaseType::Release => return None,
        ReleaseType::Beta => "releaseBeta",
        ReleaseType::Alpha => "releaseAlpha",
    };
    let (fill, text) = (p.curseforge_pill_fill, p.curseforge_pill_text);
    Some(widgets::badge(t(key), None, fill, text))
}

/// A mod's icon, or a gradient tile with the name's first letter, which
/// stands in while it loads and when it has none: round with the
/// `clipIcons` setting on, a `rounded-2xl` square with it off.
pub fn mod_icon(url: &str, name: &str, size: Rems, round: bool) -> impl IntoElement + use<> {
    let corners: AbsoluteLength = if round {
        theme::radius_pill().into()
    } else {
        theme::radius_tile().into()
    };
    let first = name.trim().chars().next();
    let hue = name
        .chars()
        .fold(0u32, |hue, char| (hue * 31 + char as u32) % 360) as f32;
    let tile = move || {
        let letter: SharedString =
            first.map_or("?".into(), |first| first.to_uppercase().to_string().into());
        div()
            .size_full()
            .rounded(corners)
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::linear_gradient(
                135.,
                gpui::linear_color_stop(gpui::hsla(hue / 360., 0.58, 0.50, 1.), 0.),
                gpui::linear_color_stop(
                    gpui::hsla(((hue + 45.) % 360.) / 360., 0.55, 0.38, 1.),
                    1.,
                ),
            ))
            .text_2xl()
            .font_weight(FontWeight::EXTRA_BOLD)
            .child(letter)
    };
    remote_images::img(url, move |icon, share| {
        div()
            .relative()
            .size(size)
            .flex_none()
            // An icon may be see-through, so its tile goes as it comes.
            .when(share < 1., |this| this.child(tile().opacity(1. - share)))
            .children(icon.map(|icon| {
                icon.absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(corners)
                    .object_fit(gpui::ObjectFit::Cover)
                    .opacity(share)
            }))
    })
}

#[cfg(test)]
pub mod tests {
    use quadrant_core::providers::{ProjectFile, ReleaseType};

    use super::*;
    use crate::pages::search::logic::tests::result;

    /// A listed file that can be installed.
    pub fn file(id: &str) -> ProjectFile {
        ProjectFile {
            id: id.into(),
            name: format!("File {id}"),
            version: id.into(),
            file_name: format!("{id}.jar"),
            minecraft_versions: Vec::new(),
            loaders: Vec::new(),
            release_type: ReleaseType::Release,
            published: Default::default(),
            download_count: 0,
            size: 0,
            distributable: true,
        }
    }

    #[test]
    fn every_project_type_has_its_own_label() {
        let label = |mod_type| crate::i18n::t_with(type_key(&mod_type), &[("source", "Modrinth")]);
        assert_eq!(label(ModType::DataPack), "Data pack from Modrinth");
        assert_eq!(label(ModType::Modpack), "Modpack");
        assert_eq!(label(ModType::ShaderPack), "Shaders from Modrinth");
        assert_eq!(label(ModType::Unknown), "Unknown");
    }

    #[test]
    fn a_search_result_downloads_until_it_is_installed() {
        let mut project = result("Sodium", ModSource::Modrinth, 0, "");
        let card = ModCard::new(project.clone(), Offer::Install);
        let actions = card_actions(&card, false, false);
        assert_eq!(actions.primary, Some(Primary::Download));
        assert!(actions.open_web);
        assert!(!actions.delete);
        assert_eq!(
            card_actions(&card, true, false).primary,
            Some(Primary::Installed)
        );
        assert_eq!(card_actions(&card, false, true).primary, None);

        project.distributable = false;
        let barred = ModCard::new(project, Offer::Install);
        assert_eq!(card_actions(&barred, false, false).primary, None);
        assert!(card_actions(&barred, false, false).open_web);
    }

    #[test]
    fn data_packs_and_installed_mods_are_not_downloadable() {
        let primary_of = |mod_type| {
            let mut pack = result("Pack", ModSource::Modrinth, 0, "");
            pack.mod_type = mod_type;
            card_actions(&ModCard::new(pack, Offer::Install), false, false).primary
        };
        assert_eq!(primary_of(ModType::DataPack), None);
        assert_eq!(primary_of(ModType::Modpack), Some(Primary::Download));

        let mut installed = result("Lithium", ModSource::Modrinth, 0, "");
        installed.url = String::new();
        let actions = card_actions(&ModCard::new(installed, Offer::Delete), false, false);
        assert_eq!(actions.primary, None);
        assert!(actions.delete);
        assert!(!actions.open_web);
    }

    #[test]
    fn an_update_check_result_offers_the_update() {
        let iris = result("Iris", ModSource::Modrinth, 0, "");
        let update = Offer::Update(UniversalModFile {
            id: None,
            file_name: "iris-2.jar".into(),
            download_url: "https://cdn.modrinth.com/iris-2.jar".into(),
            sha1: String::new(),
            sha512: None,
            size: 0,
        });
        let actions = card_actions(&ModCard::new(iris, update), false, false);
        assert_eq!(actions.primary, Some(Primary::Update));
        assert!(!actions.delete);
    }
}
