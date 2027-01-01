//! The mods that are on, with which of them each doesn't work without.

use super::PackNeeds;
use crate::modpacks::items::PackItem;

/// A mod that is on among others that are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedMod {
    pub item: PackItem,
    pub name: String,
    pub version: Option<String>,
    /// The name of its jar.
    pub file: String,
    /// The places of what it needs among the others. What nobody brings isn't
    /// in it.
    pub needs: Vec<usize>,
}

impl PackNeeds {
    /// In the order of their names.
    pub fn linked(&self) -> Vec<LinkedMod> {
        let mut on: Vec<_> = self.mods.iter().filter(|it| it.is_on).collect();
        on.sort_by_cached_key(|it| (it.name.to_lowercase(), it.path.clone()));
        let needs = |place: usize| {
            let needs = on[place].jar.needs.iter();
            let mut needs: Vec<_> = needs
                .filter_map(|need| on.iter().position(|other| other.jar.brings(need)))
                .filter(|other| *other != place)
                .collect();
            needs.sort();
            needs.dedup();
            needs
        };
        let linked = on.iter().enumerate().map(|(place, it)| LinkedMod {
            item: it.items[0].clone(),
            name: it.name.clone(),
            version: it.jar.version.clone(),
            file: (it.path.file_name().unwrap_or_default())
                .to_string_lossy()
                .into_owned(),
            needs: needs(place),
        });
        linked.collect()
    }
}
