//! What files are added to and exports are made of: a modpack, an instance, or
//! both when the one plays the other.

use gpui::App;
use quadrant_core::modpacks::FREE_MODPACK;
#[cfg(feature = "launcher")]
use quadrant_host::launcher::InstanceInfo;

#[cfg(feature = "launcher")]
use crate::instances::Instances;
use crate::local_packs::LocalPacks;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Modpack {
        name: String,
        /// The instance that plays it.
        instance: Option<String>,
    },
    /// An instance without a modpack.
    #[cfg(feature = "launcher")]
    Instance { id: String, name: String },
}

impl Target {
    pub fn of_modpack(name: &str, cx: &mut App) -> Self {
        Self::Modpack {
            name: name.to_string(),
            instance: instance_of(name, cx),
        }
    }

    /// The instance with the modpack it plays.
    #[cfg(feature = "launcher")]
    #[cfg_attr(not(test), allow(dead_code, reason = "no page has the id yet"))]
    pub fn of_instance(id: &str, cx: &mut App) -> Self {
        let instances = Instances::global(cx);
        match instances.read(cx).get(id) {
            Some(info) => Self::playing(info),
            // Until the list of them is read.
            None => Self::Instance {
                id: id.to_string(),
                name: id.to_string(),
            },
        }
    }

    #[cfg(feature = "launcher")]
    fn playing(info: &InstanceInfo) -> Self {
        let id = info.instance.id().to_string();
        match info.modpack.clone() {
            Some(name) => Self::Modpack {
                name,
                instance: Some(id),
            },
            None => Self::Instance {
                id,
                name: info.instance.name.clone(),
            },
        }
    }

    /// `None` when two have the name.
    #[cfg(feature = "launcher")]
    pub fn of_instance_named(name: &str, cx: &mut App) -> Option<Self> {
        let instances = Instances::global(cx);
        let all = instances.read(cx).all().iter();
        let mut called = all.filter(|info| info.instance.name == name);
        let target = Self::playing(called.next()?);
        called.next().is_none().then_some(target)
    }

    /// Every one there is, the modpacks first.
    pub fn all(cx: &mut App) -> Vec<Self> {
        let packs = LocalPacks::global(cx);
        let names: Vec<_> = packs.read(cx).listed().map(|it| it.name.clone()).collect();
        let mut targets = Vec::new();
        for name in &names {
            targets.push(Self::of_modpack(name, cx));
        }
        #[cfg(feature = "launcher")]
        {
            let instances = Instances::global(cx);
            let alone = instances.read(cx).all().iter();
            let alone = alone.filter(|info| info.modpack.is_none());
            targets.extend(alone.map(Self::playing));
        }
        targets
    }

    /// The modpack in use, or else the first there is.
    pub fn usual(cx: &mut App) -> Option<Self> {
        Self::applied(cx).or_else(|| Self::all(cx).into_iter().next())
    }

    pub fn applied(cx: &mut App) -> Option<Self> {
        let packs = LocalPacks::global(cx);
        let applied = packs.read(cx).applied()?.name.clone();
        (applied != FREE_MODPACK).then(|| Self::of_modpack(&applied, cx))
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Modpack { name, .. } => name,
            #[cfg(feature = "launcher")]
            Self::Instance { name, .. } => name,
        }
    }

    pub fn modpack(&self) -> Option<&str> {
        match self {
            Self::Modpack { name, .. } => Some(name),
            #[cfg(feature = "launcher")]
            Self::Instance { .. } => None,
        }
    }

    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Modpack { instance, .. } => instance.as_deref(),
            #[cfg(feature = "launcher")]
            Self::Instance { id, .. } => Some(id),
        }
    }

    /// Whose folder gets resource packs and shaders. `None` for every game that
    /// plays the modpack.
    pub fn location(&self) -> Option<String> {
        match self {
            Self::Modpack { .. } => None,
            #[cfg(feature = "launcher")]
            Self::Instance { id, .. } => Some(quadrant_core::content::instance_location_id(id)),
        }
    }
}

#[cfg(feature = "launcher")]
fn instance_of(modpack: &str, cx: &mut App) -> Option<String> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let plays_it = instances.bound_to(modpack);
    let plays_it = plays_it.or_else(|| instances.of_modpack(modpack))?;
    Some(plays_it.instance.id().to_string())
}

#[cfg(not(feature = "launcher"))]
fn instance_of(_: &str, _: &mut App) -> Option<String> {
    None
}
