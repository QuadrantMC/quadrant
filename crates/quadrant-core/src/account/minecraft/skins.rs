//! The skins kept on this computer, for every Minecraft account: the folder
//! `skins` in the data folder. Each is a PNG that has the skin's name, and one
//! that somebody puts there is a skin of the library too. `skins.json` beside
//! them has what a picture doesn't tell, and what the players of this computer
//! were last seen in.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{ErrorKind, Read as _},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    looks::WornSkin,
    skin_image::{MAX_FILE, SkinImage, SkinModel},
};
use crate::{
    Result,
    error::ErrorCode,
    fs::{is_portable_file_name, is_refused_in_names, lock_file, write_file_atomically},
};

const INDEX: &str = "skins.json";
const LOCK: &str = ".skins.lock";
const CHANGING: &str = ".changing.lock";
/// More pictures than this are somebody's folder of other things.
const MOST: usize = 1000;
const MAX_NAME: usize = 60;
/// How long Minecraft isn't asked for a change after it said that there were
/// too many.
const PAUSE: Duration = Duration::minutes(5);

/// A skin of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    /// The name of its file, which is what the library knows it by.
    pub file: String,
    pub model: SkinModel,
    /// The id of the cape it was last worn with. A player may not own that.
    pub cape: Option<String>,
    pub image: SkinImage,
}

impl Skin {
    pub fn name(&self) -> &str {
        name_of(&self.file)
    }
}

/// What can be changed of a skin. `None` leaves it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinChange {
    pub name: Option<String>,
    pub model: Option<SkinModel>,
    /// The cape it is worn with, or none.
    pub cape: Option<Option<String>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Index {
    skins: BTreeMap<String, Noted>,
    players: BTreeMap<Uuid, Seen>,
}

/// What is known of a skin beside its picture.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Noted {
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<SkinModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cape: Option<String>,
}

/// What a player was last seen in.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Seen {
    skin: Option<String>,
    /// The name of its picture at Minecraft.
    texture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paused_until: Option<DateTime<Utc>>,
}

impl Seen {
    fn is_paused(&self) -> bool {
        // A clock that was set back doesn't make it any longer.
        self.paused_until
            .is_some_and(|until| (Duration::zero()..=PAUSE).contains(&(until - Utc::now())))
    }
}

/// The library of a data folder.
#[derive(Debug, Clone)]
pub struct Skins {
    folder: PathBuf,
}

/// Held while a player's look is being changed, in any Quadrant.
pub struct Changing {
    _file: File,
}

impl Skins {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            folder: data_dir.join("skins"),
        }
    }

    /// The folder, for the user to open. It is there afterwards.
    pub fn folder(&self) -> Result<&Path> {
        std::fs::create_dir_all(&self.folder)?;
        Ok(&self.folder)
    }

    /// Every skin by its name. Files that are none are left out.
    pub fn list(&self) -> Result<Vec<Skin>> {
        let index = self.index()?;
        let mut files = self.files()?;
        files.sort_by_cached_key(|file| file.to_lowercase());
        if files.len() > MOST {
            log::warn!("Showing only {MOST} of {} skins", files.len());
            files.truncate(MOST);
        }
        let skins = files.into_iter().filter_map(|file| {
            self.read(file, &index)
                .inspect_err(|error| log::debug!("Not a skin: {error:#}"))
                .ok()
        });
        Ok(skins.collect())
    }

    pub fn get(&self, file: &str) -> Result<Skin> {
        if !is_skins_name(file) {
            return Err(ErrorCode::SkinMissing.into());
        }
        self.read(file.to_string(), &self.index()?)
    }

    fn files(&self) -> Result<Vec<String>> {
        let entries = match std::fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let names = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok());
        Ok(names.filter(|name| is_skins_name(name)).collect())
    }

    fn read(&self, file: String, index: &Index) -> Result<Skin> {
        let path = self.folder.join(&file);
        let is_small = match std::fs::metadata(&path) {
            Ok(found) => found.is_file() && found.len() <= MAX_FILE as u64,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(ErrorCode::SkinMissing.into());
            }
            Err(error) => return Err(error.into()),
        };
        if !is_small {
            return Err(ErrorCode::NotASkin.into());
        }
        let image = SkinImage::read(&std::fs::read(path)?)?;
        let noted = index.skins.get(&file).cloned().unwrap_or_default();
        Ok(Skin {
            model: noted.model.unwrap_or_else(|| image.guessed_model()),
            cape: noted.cape,
            image,
            file,
        })
    }

    /// [`Self::add`] for a PNG anywhere on this computer, which goes by its
    /// own name unless it gets another. The PNG stays where it is.
    pub fn import(
        &self,
        picture: &Path,
        name: Option<&str>,
        model: Option<SkinModel>,
    ) -> Result<Skin> {
        let mut read = Vec::new();
        // Whatever the user picks, never more of it than a skin can have.
        let file = File::open(picture)?;
        file.take(MAX_FILE as u64 + 1).read_to_end(&mut read)?;
        let own = picture.file_stem().unwrap_or_default().to_string_lossy();
        self.add(name.unwrap_or(&own), &SkinImage::read(&read)?, model)
    }

    /// Keeps `image` as a skin called `name`, or a name like it that is free.
    /// One that looks the same is there already then, and is what comes back.
    pub fn add(&self, name: &str, image: &SkinImage, model: Option<SkinModel>) -> Result<Skin> {
        self.edit_index(|index| self.add_to(index, name, image, model))
    }

    fn add_to(
        &self,
        index: &mut Index,
        name: &str,
        image: &SkinImage,
        model: Option<SkinModel>,
    ) -> Result<Skin> {
        let same = self.files()?.into_iter().find(|file| {
            let known = self.read(file.clone(), index);
            known.is_ok_and(|known| known.image == *image)
        });
        let file = match same {
            Some(file) => file,
            None => {
                let file = self.free_name(name, None)?;
                write_file_atomically(self.folder.join(&file), image.to_png()?)?;
                file
            }
        };
        if model.is_some() {
            index.skins.entry(file.clone()).or_default().model = model;
        }
        self.read(file, index)
    }

    pub fn change(&self, file: &str, change: SkinChange) -> Result<Skin> {
        self.edit_index(|index| {
            let mut file = self.existing(file)?;
            if let Some(name) = change.name.filter(|name| name.trim() != name_of(&file)) {
                let renamed = self.free_name(&name, Some(&file))?;
                std::fs::rename(self.folder.join(&file), self.folder.join(&renamed))?;
                if let Some(noted) = index.skins.remove(&file) {
                    index.skins.insert(renamed.clone(), noted);
                }
                for seen in index.players.values_mut() {
                    if seen.skin.as_ref() == Some(&file) {
                        seen.skin = Some(renamed.clone());
                    }
                }
                file = renamed;
            }
            if change.model.is_some() || change.cape.is_some() {
                let noted = index.skins.entry(file.clone()).or_default();
                noted.model = change.model.or(noted.model);
                noted.cape = change.cape.unwrap_or(noted.cape.take());
            }
            self.read(file, index)
        })
    }

    /// Deletes a skin from this computer. Whoever wears it goes on to.
    pub fn delete(&self, file: &str) -> Result<()> {
        self.edit_index(|index| {
            let file = self.existing(file)?;
            std::fs::remove_file(self.folder.join(&file))?;
            index.skins.remove(&file);
            Ok(())
        })
    }

    fn existing(&self, file: &str) -> Result<String> {
        if !is_skins_name(file) || !self.folder.join(file).is_file() {
            return Err(ErrorCode::SkinMissing.into());
        }
        Ok(file.to_string())
    }

    /// The skin that `player` was last seen in, while it is here.
    pub fn worn_by(&self, player: Uuid) -> Option<Skin> {
        let index = self.index().ok()?;
        let file = index.players.get(&player)?.skin.clone()?;
        self.read(file, &index).ok()
    }

    /// [`Self::worn_by`], if its picture at Minecraft is still `worn`.
    pub fn known(&self, player: Uuid, worn: &WornSkin) -> Option<Skin> {
        let index = self.index().ok()?;
        let seen = index.players.get(&player)?;
        if seen.texture.as_deref() != Some(worn.texture.name()) {
            return None;
        }
        self.read(seen.skin.clone()?, &index).ok()
    }

    /// Notes what `player` wears now, and adds that to the library, so that a
    /// change never loses it.
    pub fn saw(
        &self,
        player: Uuid,
        name: &str,
        worn: &WornSkin,
        image: &SkinImage,
    ) -> Result<Skin> {
        self.edit_index(|index| {
            let skin = self.add_to(index, name, image, None)?;
            let seen = index.players.entry(player).or_default();
            seen.skin = Some(skin.file.clone());
            seen.texture = Some(worn.texture.name().to_string());
            Ok(skin)
        })
    }

    /// Notes that `player` wears nothing of the library.
    pub fn saw_nothing(&self, player: Uuid) -> Result<()> {
        if self.worn_by(player).is_none() {
            return Ok(());
        }
        self.edit_index(|index| {
            let seen = index.players.entry(player).or_default();
            seen.skin = None;
            seen.texture = None;
            Ok(())
        })
    }

    /// Forgets the players, for a sign-out. Their skins stay, and so does a
    /// pause, which signing in again must not end.
    pub fn forget_players(&self) -> Result<()> {
        if self.index()?.players.is_empty() {
            return Ok(());
        }
        self.edit_index(|index| {
            index.players.retain(|_, seen| {
                (seen.skin, seen.texture) = (None, None);
                seen.is_paused()
            });
            Ok(())
        })
    }

    /// Lets one change of a look be made at a time. Fails with
    /// [`ErrorCode::Busy`] while another is.
    pub fn start_changing(&self) -> Result<Changing> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.folder()?.join(CHANGING))?;
        file.try_lock().map_err(|_| ErrorCode::Busy)?;
        Ok(Changing { _file: file })
    }

    /// Whether Minecraft should be left alone with changes to `player`.
    pub fn is_paused(&self, player: Uuid) -> bool {
        let index = self.index().unwrap_or_default();
        index.players.get(&player).is_some_and(Seen::is_paused)
    }

    pub fn pause(&self, player: Uuid) -> Result<()> {
        self.edit_index(|index| {
            let seen = index.players.entry(player).or_default();
            seen.paused_until = Some(Utc::now() + PAUSE);
            Ok(())
        })
    }

    fn index(&self) -> Result<Index> {
        let text = match std::fs::read(self.folder.join(INDEX)) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Index::default()),
            Err(error) => return Err(error.into()),
        };
        // It has nothing that couldn't be found out or chosen again.
        Ok(serde_json::from_slice(&text).unwrap_or_else(|error| {
            log::warn!("Starting {INDEX} anew: {error}");
            Index::default()
        }))
    }

    fn edit_index<T>(&self, change: impl FnOnce(&mut Index) -> Result<T>) -> Result<T> {
        let _lock = lock_file(&self.folder()?.join(LOCK))?;
        let mut index = self.index()?;
        let before = serde_json::to_vec(&index)?;
        let changed = change(&mut index)?;
        let files = self.files()?;
        index.skins.retain(|file, _| files.contains(file));
        if serde_json::to_vec(&index)? != before {
            write_file_atomically(self.folder.join(INDEX), serde_json::to_vec_pretty(&index)?)?;
        }
        Ok(changed)
    }

    /// A file name for a skin called `name` that no other skin than `own` has,
    /// on systems too that don't tell `Skin` from `skin`.
    fn free_name(&self, name: &str, own: Option<&str>) -> Result<String> {
        let taken: Vec<_> = self
            .files()?
            .into_iter()
            .filter(|file| own != Some(file))
            .map(|file| file.to_lowercase())
            .collect();
        let name: String = name
            .chars()
            .map(|c| if is_refused_in_names(c) { '_' } else { c })
            .take(MAX_NAME)
            .collect();
        let name = name
            .trim()
            .trim_start_matches('.')
            .trim_end_matches(['.', ' ']);
        let name = if is_skins_name(&format!("{name}.png")) && !name.is_empty() {
            name.to_string()
        } else {
            format!("Skin {name}").trim_end().to_string()
        };
        let mut names = std::iter::once(format!("{name}.png"))
            .chain((2..).map(|number| format!("{name} ({number}).png")));
        Ok(names
            .find(|file| !taken.contains(&file.to_lowercase()))
            .expect("there is always another number"))
    }
}

fn is_skins_name(file: &str) -> bool {
    let is_png = Path::new(file)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    is_png && !file.starts_with('.') && is_portable_file_name(file)
}

fn name_of(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(name, _)| name)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::{super::skin_image::tests::png, *};

    fn library() -> (TempDir, Skins) {
        let dir = tempfile::tempdir().unwrap();
        let skins = Skins::new(dir.path());
        (dir, skins)
    }

    fn image(red: u8) -> SkinImage {
        SkinImage::read(&png(64, 64, |_, _| [red, 0, 0, 255])).unwrap()
    }

    fn files(skins: &Skins) -> Vec<String> {
        let skins = skins.list().unwrap();
        skins.into_iter().map(|skin| skin.file).collect()
    }

    fn code(error: anyhow::Error) -> Option<ErrorCode> {
        error.downcast_ref().copied()
    }

    #[test]
    fn a_skin_is_kept_once_under_a_name_that_is_free() {
        let (_dir, skins) = library();
        assert!(files(&skins).is_empty());
        let first = skins.add("Autumn", &image(1), None).unwrap();
        assert_eq!((first.name(), first.model), ("Autumn", SkinModel::Classic));
        assert_eq!(
            skins.add("autumn", &image(2), None).unwrap().name(),
            "autumn (2)"
        );
        let again = skins
            .add("Other", &image(1), Some(SkinModel::Slim))
            .unwrap();
        assert_eq!((again.name(), again.model), ("Autumn", SkinModel::Slim));
        assert_eq!(skins.list().unwrap().len(), 2);
    }

    #[test]
    fn a_picture_from_elsewhere_is_kept_by_its_name_or_another() {
        let (dir, skins) = library();
        let picture = dir.path().join("Autumn.v2.png");
        std::fs::write(&picture, image(1).to_png().unwrap()).unwrap();
        assert_eq!(
            skins.import(&picture, None, None).unwrap().name(),
            "Autumn.v2"
        );
        std::fs::write(&picture, image(2).to_png().unwrap()).unwrap();
        let named = skins.import(&picture, Some("Leaves"), None).unwrap();
        assert_eq!(named.name(), "Leaves");
        assert!(picture.is_file(), "it is the user's");

        std::fs::write(&picture, vec![0; MAX_FILE + 1]).unwrap();
        let refused = skins.import(&picture, None, None).unwrap_err();
        assert_eq!(code(refused), Some(ErrorCode::NotASkin));
        assert_eq!(files(&skins).len(), 2);
    }

    #[test]
    fn no_name_leaves_the_folder() {
        let (_dir, skins) = library();
        for (number, name) in ["../x", "/etc/x", "..", "", "CON", "a\\b", " . ", "x\0y"]
            .into_iter()
            .enumerate()
        {
            let skin = skins.add(name, &image(number as u8), None).unwrap();
            assert!(is_skins_name(&skin.file), "{name:?}: {}", skin.file);
        }
        assert_eq!(files(&skins).len(), 8);
        for file in ["../skins/x.png", "..", "", "skins.json", "/etc/passwd"] {
            assert_eq!(
                code(skins.get(file).unwrap_err()),
                Some(ErrorCode::SkinMissing)
            );
            assert_eq!(
                code(skins.delete(file).unwrap_err()),
                Some(ErrorCode::SkinMissing)
            );
        }
    }

    #[test]
    fn a_picture_put_into_the_folder_is_a_skin() {
        let (_dir, skins) = library();
        let folder = skins.folder().unwrap();
        std::fs::write(folder.join("Dropped.PNG"), png(64, 32, |_, _| [5; 4])).unwrap();
        std::fs::write(folder.join("photo.png"), png(64, 16, |_, _| [5; 4])).unwrap();
        std::fs::write(folder.join("notes.txt"), "").unwrap();
        std::fs::write(folder.join("huge.png"), vec![0; MAX_FILE + 1]).unwrap();
        std::fs::create_dir(folder.join("folder.png")).unwrap();
        assert_eq!(files(&skins), ["Dropped.PNG"]);
    }

    #[test]
    fn what_was_chosen_follows_a_skin_to_its_new_name() {
        let (_dir, skins) = library();
        let skin = skins.add("Autumn", &image(1), None).unwrap();
        let taken = skins.add("Winter", &image(2), None).unwrap();
        let change = SkinChange {
            model: Some(SkinModel::Slim),
            cape: Some(Some("c1".into())),
            ..SkinChange::default()
        };
        skins.change(&skin.file, change).unwrap();
        let rename = |file: &str, name: &str| {
            let name = Some(name.to_string());
            let change = SkinChange {
                name,
                ..SkinChange::default()
            };
            skins.change(file, change).unwrap()
        };
        let renamed = rename(&skin.file, "Winter");
        assert_eq!(renamed.file, "Winter (2).png");
        assert_eq!(renamed.model, SkinModel::Slim);
        assert_eq!(renamed.cape.as_deref(), Some("c1"));
        assert_eq!(skins.get(&taken.file).unwrap(), taken);
        // Only the case is another, which may be the same file.
        assert_eq!(
            rename("Winter (2).png", "winter (2)").file,
            "winter (2).png"
        );

        skins.delete("winter (2).png").unwrap();
        let fresh = skins.add("winter (2)", &image(3), None).unwrap();
        assert_eq!((fresh.model, fresh.cape), (SkinModel::Classic, None));
    }

    fn worn(texture: &str) -> WornSkin {
        WornSkin {
            texture: super::super::looks::Texture::at(&format!(
                "http://textures.minecraft.net/texture/{texture}"
            ))
            .unwrap(),
            model: SkinModel::Classic,
        }
    }

    #[test]
    fn the_skin_a_player_wears_is_kept_and_known_again() {
        let (_dir, skins) = library();
        let player = Uuid::from_u128(1);
        assert!(skins.worn_by(player).is_none());
        let skin = skins.saw(player, "Notch", &worn("a"), &image(1)).unwrap();
        assert_eq!(skin.file, "Notch.png");
        assert_eq!(skins.known(player, &worn("a")).unwrap(), skin);
        assert!(skins.known(player, &worn("b")).is_none());
        assert!(skins.known(Uuid::from_u128(2), &worn("a")).is_none());

        skins.forget_players().unwrap();
        assert!(skins.worn_by(player).is_none());
        assert_eq!(files(&skins), ["Notch.png"], "the skin stays");

        skins.saw(player, "Notch", &worn("a"), &image(1)).unwrap();
        skins.delete("Notch.png").unwrap();
        assert!(skins.known(player, &worn("a")).is_none());
    }

    #[test]
    fn a_pause_is_of_one_player_and_ends() {
        let (_dir, skins) = library();
        let [player, other] = [1, 2].map(Uuid::from_u128);
        skins.pause(player).unwrap();
        skins.forget_players().unwrap();
        assert!(skins.is_paused(player) && !skins.is_paused(other));
        let set = |until: DateTime<Utc>| {
            skins
                .edit_index(|index| {
                    index.players.get_mut(&player).unwrap().paused_until = Some(until);
                    Ok(())
                })
                .unwrap();
        };
        set(Utc::now() - Duration::seconds(1));
        assert!(!skins.is_paused(player));
        set(Utc::now() + Duration::days(300));
        assert!(!skins.is_paused(player), "the clock was wrong");
    }

    #[test]
    fn one_look_is_changed_at_a_time() {
        let (dir, skins) = library();
        let changing = skins.start_changing().unwrap();
        let other = Skins::new(dir.path());
        assert_eq!(
            code(other.start_changing().err().unwrap()),
            Some(ErrorCode::Busy)
        );
        drop(changing);
        assert!(other.start_changing().is_ok());
    }

    #[test]
    fn an_index_that_cant_be_read_costs_no_skin() {
        let (_dir, skins) = library();
        skins.add("Autumn", &image(1), None).unwrap();
        std::fs::write(skins.folder().unwrap().join(INDEX), "{").unwrap();
        assert_eq!(files(&skins), ["Autumn.png"]);
        skins.add("Winter", &image(2), None).unwrap();
        assert_eq!(skins.list().unwrap().len(), 2);
    }
}
