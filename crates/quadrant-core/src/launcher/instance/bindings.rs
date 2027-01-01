//! Which instance a modpack is always played with, and what stays when its name
//! changes.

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
        self.change_each(&lock, |instance| {
            let is_bound = id == Some(instance.id());
            instance.rebind(pack, is_bound.then_some(pack));
        })
    }

    /// Keeps what the instances know of the modpack `from` after it got the name
    /// `to`: which of them it is bound to, and which got its server. Forgets it
    /// after the modpack was deleted.
    pub fn follow_name(&self, from: &str, to: Option<&str>) -> Result<()> {
        // The lock would make the folder, also for who never had an instance.
        if !self.root()?.is_dir() {
            return Ok(());
        }
        let lock = self.lock()?;
        self.change_each(&lock, |instance| {
            let bound = to.filter(|_| instance.is_bound_to(from));
            instance.rebind(from, bound);
            let given = instance.given_servers.remove(from);
            if let (Some(given), Some(to)) = (given, to) {
                instance.given_servers.insert(to.to_string(), given);
            }
        })
    }

    fn change_each(&self, lock: &InstancesLock, change: impl Fn(&mut Instance)) -> Result<()> {
        for mut instance in self.list()?.instances {
            let before = instance.clone();
            change(&mut instance);
            if instance != before {
                lock.write(&instance)?;
            }
        }
        Ok(())
    }
}

impl Instance {
    /// Replaces the binding to `pack`, if there is one, by one to `now`.
    fn rebind(&mut self, pack: &str, now: Option<&str>) {
        self.bound_modpacks.retain(|name| name != pack);
        if let Some(name) = now
            && !self.is_bound_to(name)
        {
            self.bound_modpacks.push(name.to_string());
            self.bound_modpacks.sort();
        }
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
        instances.follow_name("Pack", Some("Renamed")).unwrap();
        assert_eq!(bound("b"), ["Renamed"]);
        instances.follow_name("Renamed", None).unwrap();
        instances.bind("Other", None).unwrap();
        assert!(bound("a").is_empty() && bound("b").is_empty());
    }

    #[test]
    fn a_modpack_without_instances_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(dir.path());
        instances.follow_name("Pack", Some("Renamed")).unwrap();
        instances.follow_name("Renamed", None).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
