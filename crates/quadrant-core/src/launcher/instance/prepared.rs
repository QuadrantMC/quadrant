use std::path::PathBuf;

use super::{Instance, Instances, NewInstance, folders::Leftover};
use crate::{Result, game_dir::GameDir};

/// An instance that isn't one yet: its folder can be filled, and is deleted
/// unless [`Self::finish`] makes it one.
pub struct PreparedInstance {
    instances: Instances,
    partial: Leftover,
    instance: Instance,
}

impl Instances {
    /// A new instance whose files are to be there before it is.
    pub fn prepare(&self, new: NewInstance) -> Result<PreparedInstance> {
        let instance = Instance::new(new)?;
        let partial = self.lock()?.hidden_folder()?;
        std::fs::create_dir_all(GameDir::instance(&partial.folder).root())?;
        Ok(PreparedInstance {
            instances: self.clone(),
            partial,
            instance,
        })
    }
}

impl PreparedInstance {
    /// The folder the game will run in.
    pub fn game_folder(&self) -> PathBuf {
        GameDir::instance(&self.partial.folder).root().to_path_buf()
    }

    pub fn finish(self) -> Result<Instance> {
        let instance = self.instances.take_in(self.partial, self.instance)?;
        log::info!("Created the instance {:?}", instance.id);
        Ok(instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::options::InstanceOptions;

    fn new() -> NewInstance {
        NewInstance {
            name: "Big pack".to_string(),
            minecraft_version: "1.20.1".to_string(),
            loader: None,
            options: InstanceOptions::default(),
        }
    }

    #[test]
    fn a_prepared_instance_is_there_with_its_files_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(dir.path());
        let prepared = instances.prepare(new()).unwrap();
        std::fs::write(prepared.game_folder().join("options.txt"), "fov:1").unwrap();
        assert!(instances.list().unwrap().instances.is_empty());
        let instance = prepared.finish().unwrap();
        assert_eq!(instance.id(), "Big-pack");
        let game = instances.game_dir(instance.id()).unwrap();
        assert_eq!(
            std::fs::read(game.root().join("options.txt")).unwrap(),
            b"fov:1"
        );
        assert_eq!(instances.get("Big-pack").unwrap().name, "Big pack");

        drop(instances.prepare(new()).unwrap());
        let left: Vec<_> = std::fs::read_dir(dir.path().join("instances"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != ".instances.lock")
            .collect();
        assert_eq!(left, ["Big-pack"]);
    }
}
