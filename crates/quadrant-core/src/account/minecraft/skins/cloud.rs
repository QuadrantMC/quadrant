//! Which skins of the library the account keeps too, and what brings the two in
//! line. This only decides; [`super::sync`] does it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    super::{
        cloud_skins::{CloudSkin, SkinId, name_to_send},
        skin_image::SkinModel,
    },
    name_of,
};

/// What is remembered of the last sync.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Cloud {
    /// Whose skins these are. Empty before the first sync.
    pub(super) account: String,
    pub(super) links: BTreeMap<SkinId, Link>,
    /// The skins that were deleted here, which the account may still have.
    pub(super) removed: BTreeSet<SkinId>,
}

/// A skin that is here and at the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    /// What the account called it.
    pub(super) name: String,
    /// What it was called here then. A file can't have every name, and two
    /// can't have the same.
    pub(super) kept_as: String,
    /// What the account said.
    pub(super) model: SkinModel,
}

impl Link {
    pub(super) fn new(there: &CloudSkin, file: &str) -> Self {
        Self {
            name: there.name.clone(),
            kept_as: name_of(file).to_string(),
            model: there.model,
        }
    }
}

impl Cloud {
    pub(super) fn is_empty(&self) -> bool {
        self.account.is_empty()
    }

    /// Whether a sync has to do with the skin even where the account hasn't.
    pub(super) fn has(&self, id: &SkinId) -> bool {
        self.links.contains_key(id) || self.removed.contains(id)
    }

    pub(super) fn of(account: String) -> Self {
        Self {
            account,
            ..Self::default()
        }
    }
}

/// A file of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Here {
    pub(super) file: String,
    pub(super) id: SkinId,
    /// What somebody said about its arms. A file that was renamed by hand lost
    /// that, which is no wish to change it.
    pub(super) chosen: Option<SkinModel>,
    /// What it counts as.
    pub(super) model: SkinModel,
}

/// Something to do about one skin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// It was deleted here, so the account shouldn't have it either.
    Delete(SkinId),
    /// The account doesn't have it, so there is nothing to remember.
    Forget(SkinId),
    /// It isn't here yet, or no longer without having been deleted.
    Download(CloudSkin),
    /// It is in both places, and nobody has noted that. The name stays.
    Link { file: String, there: CloudSkin },
    /// Changes the file to what the account says now.
    Take {
        file: String,
        there: CloudSkin,
        name: bool,
        model: bool,
    },
    /// Changes the account's to what the user made of the file.
    Send {
        file: String,
        there: CloudSkin,
        name: Option<String>,
        model: Option<SkinModel>,
    },
}

/// Everything that brings the library and the account in line, where `there` is
/// all that the account has.
pub(super) fn steps(here: &[Here], cloud: &Cloud, there: &[CloudSkin]) -> Vec<Step> {
    let is_there = |id: &&SkinId| there.iter().any(|skin| skin.id == **id);
    let remembered = cloud.links.keys().chain(&cloud.removed);
    let gone = remembered
        .filter(|id| !is_there(id))
        .map(|id| Step::Forget(id.clone()));
    there
        .iter()
        .flat_map(|skin| steps_for(here, cloud, skin))
        .chain(gone)
        .collect()
}

/// [`steps`] for one skin that the account has.
pub(super) fn steps_for(here: &[Here], cloud: &Cloud, there: &CloudSkin) -> Vec<Step> {
    if cloud.removed.contains(&there.id) {
        return vec![Step::Delete(there.id.clone())];
    }
    let link = cloud.links.get(&there.id);
    let Some(here) = the_same(here, &there.id, link) else {
        return vec![Step::Download(there.clone())];
    };
    let file = here.file.clone();
    let Some(link) = link else {
        let there = there.clone();
        return vec![Step::Link { file, there }];
    };

    let takes_name = there.name != link.name;
    let takes_model =
        there.model != link.model || (here.chosen.is_none() && here.model != link.model);
    let name = name_of(&here.file);
    let sends_name = !takes_name && name != link.kept_as;
    let sends_model = !takes_model && here.model != link.model;
    let mut steps = Vec::new();
    if takes_name || takes_model {
        steps.push(Step::Take {
            file: file.clone(),
            there: there.clone(),
            name: takes_name,
            model: takes_model,
        });
    }
    if sends_name || sends_model {
        steps.push(Step::Send {
            file,
            there: there.clone(),
            name: sends_name.then(|| name_to_send(name)),
            model: sends_model.then_some(here.model),
        });
    }
    steps
}

/// The file that has this picture. Somebody can have copied it. Then it is the
/// one that it was at the last sync.
pub(super) fn the_same<'a>(here: &'a [Here], id: &SkinId, link: Option<&Link>) -> Option<&'a Here> {
    let mut same = here.iter().filter(|here| here.id == *id);
    let is_known = |here: &&Here| link.is_some_and(|link| name_of(&here.file) == link.kept_as);
    same.clone().find(is_known).or_else(|| same.next())
}

#[cfg(test)]
mod tests {
    use super::{super::super::cloud_skins::tests::image, SkinModel::*, *};

    fn id(number: u8) -> SkinId {
        SkinId::of(&image(number))
    }

    fn here(file: &str, number: u8, chosen: Option<SkinModel>) -> Here {
        Here {
            file: format!("{file}.png"),
            id: id(number),
            chosen,
            model: chosen.unwrap_or_default(),
        }
    }

    fn there(name: &str, model: SkinModel) -> CloudSkin {
        CloudSkin {
            id: id(1),
            name: name.to_string(),
            model,
        }
    }

    /// Skin 1 as it was at the last sync: what the account called it, what it
    /// was called here, and its model.
    type Linked<'a> = Option<(&'a str, &'a str, SkinModel)>;

    fn cloud(linked: Linked) -> Cloud {
        let link = linked.map(|(name, kept_as, model)| {
            let (name, kept_as) = (name.to_string(), kept_as.to_string());
            let link = Link {
                name,
                kept_as,
                model,
            };
            (id(1), link)
        });
        Cloud {
            links: link.into_iter().collect(),
            ..Cloud::of("user-1".to_string())
        }
    }

    fn take(file: &str, there: CloudSkin, name: bool, model: bool) -> Step {
        Step::Take {
            file: format!("{file}.png"),
            there,
            name,
            model,
        }
    }

    fn send(file: &str, there: CloudSkin, name: Option<&str>, model: Option<SkinModel>) -> Step {
        Step::Send {
            file: format!("{file}.png"),
            there,
            name: name.map(str::to_string),
            model,
        }
    }

    #[test]
    fn a_skin_that_isnt_linked_is_linked_or_downloaded() {
        let at_account = there("Autumn", Slim);
        let link = |file: &str| Step::Link {
            file: file.to_string(),
            there: at_account.clone(),
        };
        let download = || Step::Download(at_account.clone());
        for (library, expected) in [
            (vec![], vec![download()]),
            (vec![here("Autumn", 2, None)], vec![download()]),
            (vec![here("Mine", 1, Some(Classic))], vec![link("Mine.png")]),
            (
                vec![here("A", 1, None), here("B", 1, None)],
                vec![link("A.png")],
            ),
        ] {
            let found = steps(&library, &cloud(None), std::slice::from_ref(&at_account));
            assert_eq!(found, expected, "{library:?}");
        }
        // What is only here is nobody's business.
        assert!(steps(&[here("Mine", 1, None)], &cloud(None), &[]).is_empty());
    }

    #[test]
    fn a_change_goes_to_where_it_wasnt_made() {
        let long = "x".repeat(70);
        let cut = "x".repeat(60);
        // The link, the file, the account's, and what follows.
        for (linked, file, account, expected) in [
            // Nothing changed, however different the names are.
            (
                ("A", "A", Slim),
                here("A", 1, Some(Slim)),
                ("A", Slim),
                vec![],
            ),
            (
                ("a/b", "a_b", Slim),
                here("a_b", 1, Some(Slim)),
                ("a/b", Slim),
                vec![],
            ),
            (
                ("A", "A (2)", Slim),
                here("A (2)", 1, Some(Slim)),
                ("A", Slim),
                vec![],
            ),
            (
                (&cut, &long, Slim),
                here(&long, 1, Some(Slim)),
                (&cut, Slim),
                vec![],
            ),
            // Changed at the account.
            (
                ("A", "A", Slim),
                here("A", 1, Some(Slim)),
                ("B", Slim),
                vec![take("A", there("B", Slim), true, false)],
            ),
            (
                ("A", "A", Slim),
                here("A", 1, Some(Slim)),
                ("A", Classic),
                vec![take("A", there("A", Classic), false, true)],
            ),
            // Changed here.
            (
                ("A", "A", Slim),
                here("B", 1, Some(Slim)),
                ("A", Slim),
                vec![send("B", there("A", Slim), Some("B"), None)],
            ),
            (
                ("A", "A", Slim),
                here("A", 1, Some(Classic)),
                ("A", Slim),
                vec![send("A", there("A", Slim), None, Some(Classic))],
            ),
            (
                ("A", "A", Slim),
                here(&long, 1, Some(Slim)),
                ("A", Slim),
                vec![send(&long, there("A", Slim), Some(&cut), None)],
            ),
            // Changed in both places: the account wins.
            (
                ("A", "A", Slim),
                here("B", 1, Some(Slim)),
                ("C", Slim),
                vec![take("B", there("C", Slim), true, false)],
            ),
            // Unless it is something else that was changed.
            (
                ("A", "A", Slim),
                here("B", 1, Some(Slim)),
                ("A", Classic),
                vec![
                    take("B", there("A", Classic), false, true),
                    send("B", there("A", Classic), Some("B"), None),
                ],
            ),
            // Renamed by hand, after which nobody knows the model.
            (
                ("A", "A", Slim),
                here("B", 1, None),
                ("A", Slim),
                vec![
                    take("B", there("A", Slim), false, true),
                    send("B", there("A", Slim), Some("B"), None),
                ],
            ),
        ] {
            let (name, model) = account;
            let account = [there(name, model)];
            let found = steps(std::slice::from_ref(&file), &cloud(Some(linked)), &account);
            assert_eq!(found, expected, "{linked:?} {file:?} {account:?}");
        }
    }

    #[test]
    fn a_linked_skin_that_is_missing_somewhere() {
        let linked = Some(("A", "A", Slim));
        let account = [there("A", Slim)];
        let download = vec![Step::Download(account[0].clone())];
        // Its file is gone, or has another picture now.
        assert_eq!(steps(&[], &cloud(linked), &account), download);
        let edited = [here("A", 2, Some(Slim))];
        assert_eq!(steps(&edited, &cloud(linked), &account), download);
        // It was deleted on the website or by another computer.
        for library in [vec![here("A", 1, None)], vec![]] {
            assert_eq!(
                steps(&library, &cloud(linked), &[]),
                [Step::Forget(id(1))],
                "{library:?}"
            );
        }
    }

    #[test]
    fn a_skin_that_was_deleted_here_goes_from_the_account() {
        let mut cloud = cloud(None);
        cloud.removed.insert(id(1));
        let account = [there("A", Slim)];
        assert_eq!(steps(&[], &cloud, &account), [Step::Delete(id(1))]);
        // Also when the picture came back, which makes it another skin.
        let library = [here("A", 1, None)];
        assert_eq!(steps(&library, &cloud, &account), [Step::Delete(id(1))]);
        assert_eq!(steps(&library, &cloud, &[]), [Step::Forget(id(1))]);
    }

    #[test]
    fn of_two_files_with_the_picture_the_linked_one_counts() {
        let library = [here("A", 1, Some(Classic)), here("B", 1, Some(Slim))];
        let account = [there("Autumn", Slim)];
        let linked = cloud(Some(("Autumn", "B", Slim)));
        assert!(steps(&library, &linked, &account).is_empty());
    }
}
