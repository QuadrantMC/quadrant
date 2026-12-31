//! Where resource packs and shaders are installed from the Search and mod install
//! pages: into a modpack, or to the content location of one game. "Install to"
//! shows only when there is more than one place.

use gpui::{App, AppContext as _, Context, Entity, SharedString, Window};
use gpui_component::select::{SearchableVec, Select, SelectState};
use quadrant_core::{
    content::{ContentLocation, ContentLocationKind, MINECRAFT_LOCATION_ID},
    models::{ContentKind, LocalModpack, ModType},
};
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    i18n::t_with,
    loadable::Reload,
    pages::{installed_content::location_title, mod_ui::pack_label},
    widgets::Choice,
};

/// Whether this kind of content can be sent to a location of its own.
pub fn is_pack(mod_type: ModType) -> bool {
    ContentKind::of(mod_type).is_some()
}

/// How a location reads in the picker, saying which ones Prism Launcher owns.
pub fn option_label(location: &ContentLocation) -> SharedString {
    let title = location_title(location);
    match location.kind {
        ContentLocationKind::Minecraft => title,
        ContentLocationKind::Prism => t_with("installedContentPrismOption", &[("name", &title)]),
        #[cfg(feature = "launcher")]
        ContentLocationKind::Instance => title,
    }
}

/// Where something is installed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// The modpack of this name.
    Modpack(String),
    /// The content location of this id.
    Location(String),
}

impl Place {
    /// Where an install for `modpack` and `location` goes, as the host has it.
    pub fn of(modpack: Option<&str>, location: Option<&str>) -> Self {
        match (location, modpack) {
            (Some(location), _) => Self::Location(location.into()),
            (None, Some(modpack)) => Self::Modpack(modpack.into()),
            (None, None) => Self::Location(MINECRAFT_LOCATION_ID.into()),
        }
    }
}

/// What the install page offers: every modpack, then every location.
pub fn places<'a>(
    modpacks: impl IntoIterator<Item = &'a LocalModpack>,
    locations: &[ContentLocation],
) -> Vec<Choice<Place>> {
    let modpacks = modpacks.into_iter().map(|modpack| {
        let place = Place::Modpack(modpack.name.clone());
        Choice::new(pack_label(modpack), place)
    });
    let locations = locations.iter().map(|location| {
        let place = Place::Location(location.id.clone());
        Choice::new(option_label(location), place)
    });
    modpacks.chain(locations).collect()
}

/// Whether the user has to see `places`. An only game is where it goes by itself,
/// and into an only modpack goes what was meant for it.
pub fn is_choice(places: &[Choice<Place>]) -> bool {
    match places {
        [] => false,
        [only] => matches!(only.value, Place::Modpack(_)),
        _ => true,
    }
}

/// The one of `places` that the install page starts on: where the opener said,
/// else the first location, since a modpack only gets what was meant for it.
pub fn initial_place(
    places: &[Choice<Place>],
    target: Option<&str>,
    location: Option<&str>,
) -> Option<Place> {
    let listed = |place: Place| places.iter().any(|it| it.value == place).then_some(place);
    let location = location.and_then(|id| listed(Place::Location(id.into())));
    let first = || {
        let mut places = places.iter().map(|it| &it.value);
        places
            .find(|place| matches!(place, Place::Location(_)))
            .cloned()
    };
    location
        .or_else(|| target.and_then(|name| listed(Place::Modpack(name.into()))))
        .or_else(first)
}

/// The choices of Search's picker: the picked modpack if `into_modpack`, or else
/// whatever the install page starts on, then every location.
fn choices(locations: &[ContentLocation], into_modpack: bool) -> Vec<Choice<Option<String>>> {
    let first = if into_modpack {
        "installedContentInstallModpack"
    } else {
        "installedContentInstallAuto"
    };
    std::iter::once(Choice::translated(first, None))
        .chain(
            locations
                .iter()
                .map(|location| Choice::new(option_label(location), Some(location.id.clone()))),
        )
        .collect()
}

type PickLocation = SelectState<SearchableVec<Choice<Option<String>>>>;

pub struct LocationPicker {
    /// The locations' names only; their packs are never listed here.
    locations: Vec<ContentLocation>,
    /// Whether a modpack is picked to install into, which is a place too.
    into_modpack: bool,
    select: Entity<PickLocation>,
    loading: Reload,
}

impl LocationPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            locations: Vec::new(),
            into_modpack: false,
            select: cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx)),
            loading: Reload::default(),
        }
    }

    /// Offers `locations`, starting on `selected`.
    pub fn set_locations(
        &mut self,
        locations: Vec<ContentLocation>,
        selected: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choices = choices(&locations, self.into_modpack);
        self.select.update(cx, |select, cx| {
            select.set_items(SearchableVec::new(choices), window, cx);
            select.set_selected_value(&selected, window, cx);
        });
        self.locations = locations;
        cx.notify();
    }

    /// Offers the picked modpack, or no longer.
    pub fn offer_modpack(&mut self, offered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.into_modpack != offered {
            let picked = self.selected(cx);
            self.into_modpack = offered;
            let locations = std::mem::take(&mut self.locations);
            self.set_locations(locations, picked, window, cx);
        }
    }

    /// Search's picker: for a pack, every location after the first choice,
    /// which it starts on; for a mod, nothing. A host that can't list the
    /// locations costs the picker, not the install.
    pub fn load_for_search(
        &mut self,
        mod_type: ModType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_locations(Vec::new(), None, window, cx);
        self.loading = Reload::default();
        if is_pack(mod_type) {
            self.list_for_search(None, window, cx);
        }
    }

    /// Lists Search's locations again, keeping the one picked while it is
    /// still there.
    pub fn revalidate(&mut self, mod_type: ModType, window: &mut Window, cx: &mut Context<Self>) {
        if is_pack(mod_type) && self.loading.ask() {
            let picked = self.selected(cx);
            self.list_for_search(picked, window, cx);
        }
    }

    fn list_for_search(
        &mut self,
        picked: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task =
            Backend::global(cx).run(cx, |host| async move { host.get_installed_content(false) });
        self.loading
            .start(cx.spawn_in(window, async move |this, cx| {
                let locations = task.await.unwrap_or_else(|error| {
                    log::warn!("Listing content locations failed: {error:#}");
                    Vec::new()
                });
                let picked =
                    picked.filter(|id| locations.iter().any(|location| &location.id == id));
                let _ = this.update_in(cx, |this, window, cx| {
                    this.set_locations(locations, picked, window, cx);
                    if this.loading.landed() {
                        let picked = this.selected(cx);
                        this.list_for_search(picked, window, cx);
                    }
                });
            }));
    }

    /// The location the user picked, or `None` for the first choice.
    pub fn selected(&self, cx: &App) -> Option<String> {
        let picked = || self.select.read(cx).selected_value().cloned().flatten();
        self.has_choice().then(picked).flatten()
    }

    fn has_choice(&self) -> bool {
        self.locations.len() + usize::from(self.into_modpack) > 1
    }

    /// The select, while there is more than one place to choose from.
    pub fn select(&self) -> Option<Select<SearchableVec<Choice<Option<String>>>>> {
        self.has_choice().then(|| Select::new(&self.select))
    }
}

/// Lists the location names for an install page that will offer them.
pub fn list_for(host: &QuadrantHost, mod_type: ModType) -> Vec<ContentLocation> {
    if !is_pack(mod_type) {
        return Vec::new();
    }
    host.get_installed_content(false).unwrap_or_else(|error| {
        log::warn!("Listing content locations failed: {error:#}");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use gpui_component::select::SelectItem as _;
    use quadrant_core::models::ModLoader;

    use super::*;
    use crate::pages::search::logic::tests::modpack;

    fn location(id: &str, kind: ContentLocationKind, name: &str) -> ContentLocation {
        ContentLocation {
            id: id.into(),
            kind,
            name: name.into(),
            path: String::new(),
            minecraft_version: None,
            mod_loader: None,
            sections: Vec::new(),
        }
    }

    fn two() -> Vec<ContentLocation> {
        vec![
            location("minecraft", ContentLocationKind::Minecraft, ""),
            location("prism:survival", ContentLocationKind::Prism, "Survival"),
        ]
    }

    #[test]
    fn only_packs_have_a_location() {
        assert!(is_pack(ModType::ResourcePack));
        assert!(is_pack(ModType::ShaderPack));
        assert!(!is_pack(ModType::Mod));
    }

    #[test]
    fn prism_locations_say_so() {
        let titles = |into_modpack| -> Vec<_> {
            let choices = choices(&two(), into_modpack).into_iter();
            choices.map(|it| (it.title(), it.value)).collect()
        };
        assert_eq!(
            titles(false),
            [
                ("Automatic".into(), None),
                ("Minecraft folder".into(), Some("minecraft".into())),
                (
                    "Survival (Prism Launcher)".into(),
                    Some("prism:survival".into())
                ),
            ]
        );
        assert_eq!(titles(true)[0], ("Into the modpack".into(), None));
    }

    #[test]
    fn the_install_page_starts_where_its_opener_said() {
        let alpha = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let places = places([&alpha], &two());
        let titles: Vec<_> = places.iter().map(|place| place.title()).collect();
        assert_eq!(
            titles,
            [
                "Alpha · Fabric · 1.21.1",
                "Minecraft folder",
                "Survival (Prism Launcher)"
            ]
        );
        // Quadrant alone plays, and has no game yet.
        assert!(is_choice(&places) && is_choice(&places[..1]) && !is_choice(&places[1..2]));
        assert_eq!(initial_place(&places[..1], None, None), None);
        let start = |target, location| initial_place(&places, target, location).unwrap();
        let into_alpha = Place::Modpack("Alpha".into());
        let to = |id: &str| Place::Location(id.into());
        assert_eq!(start(None, None), to("minecraft"));
        assert_eq!(start(Some("Alpha"), None), into_alpha);
        assert_eq!(
            start(Some("Alpha"), Some("prism:survival")),
            to("prism:survival")
        );
        assert_eq!(start(Some("Alpha"), Some("prism:gone")), into_alpha);
        assert_eq!(start(Some("Gone"), None), to("minecraft"));
    }
}
