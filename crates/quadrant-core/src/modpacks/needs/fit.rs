//! Whether another file of a mod would work with the rest of its pack.

use std::path::Path;

use super::{PackNeeds, jar_mod::read_jar};
use crate::{jar::about::Range, models::ModLoader, modpacks::items::PackItem};

/// What a file has to be to work in a pack.
#[derive(Debug, Clone)]
pub(crate) struct Wanted {
    minecraft: String,
    loader: ModLoader,
    /// The id it has to bring, if one is missing.
    id: Option<String>,
    /// What the other mods ask of it, each by the id it asks for.
    asked: Vec<(String, Vec<Range>)>,
    /// The other mods that are on, by their ids.
    others: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    No,
    /// The others can use it, but it asks for other versions of them.
    AsksForMore,
    Yes,
}

impl PackNeeds {
    /// The mods that are on and need what goes by `id` in jars.
    pub(crate) fn asking_for(&self, id: &str) -> Vec<&PackItem> {
        let id = id.to_lowercase();
        let on = self.mods.iter().filter(|it| it.is_on);
        let asking = on.filter(|it| it.jar.versions.iter().any(|(asked, _)| *asked == id));
        asking.map(|it| &it.items[0]).collect()
    }

    /// A mod of the pack that is off and is `id` itself. One that only has it
    /// inside may be off for a reason of its own.
    pub(crate) fn off_with(&self, id: &str) -> Option<&PackItem> {
        let id = id.to_lowercase();
        let mut off = self.mods.iter().filter(|it| !it.is_on);
        off.find(|it| it.jar.own.contains(&id))
            .map(|it| &it.items[0])
    }

    /// What a mod has to be that brings the missing `id`.
    pub(crate) fn wanted_for(&self, id: &str, minecraft: &str, loader: ModLoader) -> Wanted {
        let id = id.to_lowercase();
        Wanted {
            asked: self.asked_of(std::slice::from_ref(&id), None),
            id: Some(id),
            others: self.others(None),
            minecraft: minecraft.to_string(),
            loader,
        }
    }

    /// What another file has to be in place of the one that `item` has.
    pub(crate) fn wanted_instead(
        &self,
        item: &PackItem,
        minecraft: &str,
        loader: ModLoader,
    ) -> Wanted {
        let it = self.mods.iter().find(|it| it.items.contains(item));
        let own = it.map_or(&[][..], |it| &it.jar.own);
        Wanted {
            id: None,
            asked: self.asked_of(own, Some(item)),
            others: self.others(Some(item)),
            minecraft: minecraft.to_string(),
            loader,
        }
    }

    fn asked_of(&self, ids: &[String], but: Option<&PackItem>) -> Vec<(String, Vec<Range>)> {
        let versions = self.on_but(but).flat_map(|it| &it.jar.versions);
        versions
            .filter(|(id, _)| ids.contains(id))
            .cloned()
            .collect()
    }

    fn others(&self, but: Option<&PackItem>) -> Vec<(String, String)> {
        let with_version = self.on_but(but).filter_map(|it| {
            let version = it.jar.version.as_ref()?;
            Some(it.jar.own.iter().map(|id| (id.clone(), version.clone())))
        });
        with_version.flatten().collect()
    }

    fn on_but<'a>(&'a self, but: Option<&'a PackItem>) -> impl Iterator<Item = &'a super::PackMod> {
        self.mods
            .iter()
            .filter(move |it| it.is_on && but.is_none_or(|but| !it.items.contains(but)))
    }
}

impl Wanted {
    /// How the jar at `path` fits, by what it says itself. The versions that
    /// providers list are only what authors typed there.
    pub fn fit(&self, path: &Path) -> Fit {
        let jar = read_jar(path, self.loader);
        let has_id = self.id.as_ref().is_none_or(|id| jar.brings.contains(id));
        let own_version = jar.version.as_deref();
        let is_allowed = self.asked.iter().all(|(id, ranges)| {
            // Without a version of its own nothing speaks against it, and one
            // that comes inside another jar has a version nobody knows here.
            let version = own_version.filter(|_| jar.own.contains(id));
            jar.brings.contains(id) && version.is_none_or(|it| !self.refuse(ranges, it))
        });
        let for_game = |(id, ranges): &(String, Vec<Range>)| {
            id != "minecraft" || !Range::refuse(ranges, &self.minecraft)
        };
        if !has_id || !is_allowed || !jar.versions.iter().all(for_game) {
            return Fit::No;
        }
        let gets_all = jar.versions.iter().all(|(id, ranges)| {
            let mut others = self.others.iter().filter(|(other, _)| other == id);
            others.all(|(_, version)| !self.refuse(ranges, version))
        });
        if gets_all { Fit::Yes } else { Fit::AsksForMore }
    }

    /// Whether `listed`, what a provider calls a version, looks like one that
    /// the others can use. Only good for deciding where to look first.
    pub fn may_fit(&self, listed: &str) -> bool {
        let numbers = listed.split(['-', '+', '_', ' ']).map(|part| {
            part.trim_start_matches(|c: char| !c.is_ascii_digit())
                .trim_end_matches('.')
        });
        let mut own = numbers.filter(|part| part.contains('.') && *part != self.minecraft);
        let Some(version) = own.next() else {
            return true;
        };
        let mut asked = self.asked.iter();
        asked.all(|(_, ranges)| !self.refuse(ranges, version))
    }

    /// Forge's mods often have the game's version before their own.
    fn refuse(&self, ranges: &[Range], version: &str) -> bool {
        let own = version
            .strip_prefix(&self.minecraft)
            .and_then(|rest| rest.strip_prefix('-'));
        Range::refuse(ranges, version) && own.is_none_or(|own| Range::refuse(ranges, own))
    }
}
