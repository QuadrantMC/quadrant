use quadrant_core::launcher::options::InstanceOptions;

/// The options that are chosen together: an instance has all of a group
/// itself, or follows the settings in all of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Java,
    Memory,
    Arguments,
    Environment,
    Commands,
    Window,
    /// Only an instance has this one.
    QuickPlay,
    Graphics,
}

impl Group {
    /// Makes this group in `to` as it is in `from`.
    pub fn copy(self, from: &InstanceOptions, to: &mut InstanceOptions) {
        match self {
            Self::Java => to.java.clone_from(&from.java),
            Self::Memory => {
                to.min_memory = from.min_memory;
                to.max_memory = from.max_memory;
            }
            Self::Arguments => {
                to.jvm_args.clone_from(&from.jvm_args);
                to.game_args.clone_from(&from.game_args);
            }
            Self::Environment => to.env.clone_from(&from.env),
            Self::Commands => {
                to.wrapper.clone_from(&from.wrapper);
                to.pre_launch.clone_from(&from.pre_launch);
                to.post_exit.clone_from(&from.post_exit);
            }
            Self::Window => to.window = from.window,
            Self::QuickPlay => to.quick_play.clone_from(&from.quick_play),
            Self::Graphics => to.graphics = from.graphics,
        }
    }

    /// Whether `options` have anything of this group themselves.
    pub fn is_own(self, options: &InstanceOptions) -> bool {
        let mut only = InstanceOptions::default();
        self.copy(options, &mut only);
        only != InstanceOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_is_copied_without_the_others() {
        let own = InstanceOptions {
            max_memory: Some(2048),
            game_args: Some("--x".to_string()),
            pre_launch: Some(String::new()),
            ..Default::default()
        };
        let mut other = InstanceOptions {
            min_memory: Some(512),
            jvm_args: Some("-Da=1".to_string()),
            ..Default::default()
        };
        Group::Memory.copy(&own, &mut other);
        assert_eq!((other.min_memory, other.max_memory), (None, Some(2048)));
        assert_eq!(other.jvm_args.as_deref(), Some("-Da=1"));

        assert!(Group::Arguments.is_own(&own));
        // An empty command is one that is run in place of the settings': none.
        assert!(Group::Commands.is_own(&own));
        assert!(!Group::Java.is_own(&own));
    }
}
