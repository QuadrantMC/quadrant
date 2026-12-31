//! Which skin somebody means who saw the library a while ago.

use super::{super::cloud_skins::SkinId, Skin, Skins, cloud::the_same, index::Index};
use crate::{Result, error::ErrorCode};

/// A skin as somebody saw it. By the time they do something to it, a sync can
/// have given its file another name, and that name to another skin. So it is
/// the picture that says which skin is meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinRef {
    /// Where it was then.
    pub file: String,
    pub id: SkinId,
}

impl Skin {
    pub fn as_seen(&self) -> SkinRef {
        SkinRef {
            file: self.file.clone(),
            id: self.id.clone(),
        }
    }
}

impl Skins {
    pub fn get(&self, seen: &SkinRef) -> Result<Skin> {
        self.edit_index(|index| self.find(index, seen))
    }

    /// The skin that has the picture now. Where there are copies of it, that is
    /// the one that was seen, unless it is gone or has another name.
    pub(super) fn find(&self, index: &Index, seen: &SkinRef) -> Result<Skin> {
        if self.files()?.contains(&seen.file)
            && let Ok(skin) = self.read(seen.file.clone(), index)
            && skin.id == seen.id
        {
            return Ok(skin);
        }
        let here = self.all_here(index)?;
        let link = index.cloud.links.get(&seen.id);
        let found = the_same(&here, &seen.id, link).ok_or(ErrorCode::SkinMissing)?;
        self.read(found.file.clone(), index)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::{
        super::{
            super::cloud_skins::tests::image,
            SkinChange,
            cloud::{Cloud, Link},
        },
        *,
    };

    fn library(skins: &[(&str, u8)]) -> (TempDir, Skins) {
        let dir = tempfile::tempdir().unwrap();
        let library = Skins::new(dir.path());
        let folder = library.folder().unwrap();
        for (name, picture) in skins {
            let png = image(*picture).to_png().unwrap();
            std::fs::write(folder.join(name), png).unwrap();
        }
        (dir, library)
    }

    fn seen(file: &str, picture: u8) -> SkinRef {
        SkinRef {
            file: file.to_string(),
            id: SkinId::of(&image(picture)),
        }
    }

    #[test]
    fn a_skin_is_found_by_its_picture() {
        let (_dir, skins) = library(&[("A.png", 2), ("B.png", 1), ("C.png", 1)]);
        for (file, picture, found) in [
            ("A.png", 2, Some("A.png")),
            ("C.png", 1, Some("C.png")),
            // Another skin has its name now.
            ("A.png", 1, Some("B.png")),
            ("Gone.png", 2, Some("A.png")),
            ("A.png", 3, None),
        ] {
            let got = skins.get(&seen(file, picture)).ok();
            assert_eq!(got.map(|skin| skin.file).as_deref(), found, "{file}");
        }
        // Of two copies, a sync renamed the one that the account knows.
        let link = Link {
            name: "C".to_string(),
            kept_as: "C".to_string(),
            model: Default::default(),
        };
        let edited = skins.edit_index(|index| {
            index.cloud = Cloud::of("user-1".to_string());
            index.cloud.links.insert(SkinId::of(&image(1)), link);
            Ok(())
        });
        edited.unwrap();
        assert_eq!(skins.get(&seen("A.png", 1)).unwrap().file, "C.png");
    }

    #[test]
    fn a_change_spares_the_skin_that_has_the_name_now() {
        let (_dir, skins) = library(&[("Autumn.png", 2), ("Leaves.png", 1)]);
        let autumn = seen("Autumn.png", 1);
        let change = SkinChange {
            cape: Some(Some("c1".to_string())),
            ..SkinChange::default()
        };
        assert_eq!(skins.change(&autumn, change).unwrap().file, "Leaves.png");
        assert_eq!(skins.delete(&autumn).unwrap().file, "Leaves.png");
        let left = skins.list().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(
            (left[0].file.as_str(), &left[0].cape),
            ("Autumn.png", &None)
        );
        assert!(skins.delete(&autumn).is_err());
    }
}
