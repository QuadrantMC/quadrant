//! Which instance a modpack is always played with.

use super::{Instance, Instances, place::InstancesLock};
use crate::Result;

impl Instances {
    /// Has the modpack `pack` always played with the instance `id`, and with no
    /// other, or with none in particular.
    pub fn bind(&self, pack: &str, id: Option<&str>) -> Result<()> {
        let lock = self.lock()?;
        if let Some(id) = id {
            // Before the others lose it.
            self.get(id)?;
        }
        self.rebind(&lock, pack, |instance, _| {
            (id == Some(instance.id())).then_some(pack)
        })
    }

    /// Keeps the binding of the modpack `from` after it got the name `to`, or
    /// forgets it after the modpack was deleted.
    pub fn follow_binding(&self, from: &str, to: Option<&str>) -> Result<()> {
        // The lock would make the folder, also for who never had an instance.
        if !self.root()?.is_dir() {
            return Ok(());
        }
        let lock = self.lock()?;
        self.rebind(&lock, from, |_, was_bound| to.filter(|_| was_bound))
    }

    /// Replaces the binding to `pack` in every instance by what `now` says for
    /// it and for whether it was bound.
    fn rebind<'a>(
        &self,
        lock: &InstancesLock,
        pack: &str,
        now: impl Fn(&Instance, bool) -> Option<&'a str>,
    ) -> Result<()> {
        for mut instance in self.list()?.instances {
            let before = instance.bound_modpacks.clone();
            let bound = now(&instance, instance.is_bound_to(pack));
            instance.bound_modpacks.retain(|name| name != pack);
            if let Some(name) = bound
                && !instance.is_bound_to(name)
            {
                instance.bound_modpacks.push(name.to_string());
                instance.bound_modpacks.sort();
            }
            if instance.bound_modpacks != before {
                lock.write(&instance)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::instance::NewInstance;

    #[test]
    fn a_modpack_is_bound_to_one_instance() {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(dir.path());
        for name in ["a", "b"] {
            let new = NewInstance {
                name: name.into(),
                minecraft_version: "1.21.1".into(),
                loader: None,
                options: Default::default(),
            };
            instances.create(new).unwrap();
        }
        let bound = |id: &str| instances.get(id).unwrap().bound_modpacks;
        instances.bind("Pack", Some("a")).unwrap();
        instances.bind("Other", Some("a")).unwrap();
        assert_eq!(bound("a"), ["Other", "Pack"]);
        instances.bind("Pack", Some("b")).unwrap();
        assert_eq!(
            (bound("a"), bound("b")),
            (vec!["Other".into()], vec!["Pack".into()])
        );
        assert!(instances.bind("Pack", Some("gone")).is_err());
        assert_eq!(bound("b"), ["Pack"]);

        let copy = instances.duplicate("b", "c", true).unwrap();
        assert!(copy.bound_modpacks.is_empty(), "it has one instance");
        instances.follow_binding("Pack", Some("Renamed")).unwrap();
        assert_eq!(bound("b"), ["Renamed"]);
        instances.follow_binding("Renamed", None).unwrap();
        instances.bind("Other", None).unwrap();
        assert!(bound("a").is_empty() && bound("b").is_empty());
    }

    #[test]
    fn a_modpack_without_instances_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(dir.path());
        instances.follow_binding("Pack", Some("Renamed")).unwrap();
        instances.follow_binding("Renamed", None).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
