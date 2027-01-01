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
    /// The card that draws the game, and Zink.
    Graphics,
    /// What Quadrant does meanwhile.
    WhilePlaying,
    /// Whether worlds are backed up before something else opens them.
    Backups,
}

impl Group {
    const ALL: [Self; 10] = [
        Self::Java,
        Self::Memory,
        Self::Arguments,
        Self::Environment,
        Self::Commands,
        Self::Window,
        Self::QuickPlay,
        Self::Graphics,
        Self::WhilePlaying,
        Self::Backups,
    ];

    /// `own` with all of each group that it has something of. The rest of those
    /// is as in `defaults`, which is what the game is started with: `quadrantmc`
    /// can set one option by itself.
    pub fn complete(own: &InstanceOptions, defaults: &InstanceOptions) -> InstanceOptions {
        let mut whole = own.clone().or(defaults);
        if let (Some(min), Some(max)) = (whole.min_memory, whole.max_memory) {
            whole.min_memory = Some(min.min(max));
        }
        let mut complete = InstanceOptions::default();
        for group in Self::ALL.into_iter().filter(|group| group.is_own(own)) {
            group.copy(&whole, &mut complete);
        }
        complete
    }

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
            Self::Graphics => {
                to.graphics_card = from.graphics_card;
                to.graphics = from.graphics;
            }
            Self::WhilePlaying => {
                to.while_playing = from.while_playing;
                to.open_log = from.open_log;
            }
            Self::Backups => to.back_up_worlds = from.back_up_worlds,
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
    fn a_half_group_is_completed_from_the_settings() {
        let own = InstanceOptions {
            max_memory: Some(1024),
            wrapper: Some("nice".to_string()),
            ..Default::default()
        };
        let defaults = InstanceOptions {
            min_memory: Some(2048),
            jvm_args: Some("-Da=1".to_string()),
            wrapper: Some("gamemoderun".to_string()),
            post_exit: Some("sync".to_string()),
            ..Default::default()
        };
        let complete = Group::complete(&own, &defaults);
        // At its start it can't have more than at most.
        assert_eq!(complete.min_memory, Some(1024));
        assert_eq!(complete.wrapper.as_deref(), Some("nice"));
        assert_eq!(complete.post_exit.as_deref(), Some("sync"));
        assert_eq!(complete.jvm_args, None, "it follows all of these");
    }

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
