//! Variables that something else has set for Java: an old program's installer,
//! a tutorial, a profile script. `_JAVA_OPTIONS=-Xmx512M` even wins over what an
//! instance says, and nobody looks for it there. So none reaches a Java that
//! Quadrant starts. Who wants one for a game sets it in Quadrant.

const LEFTOVERS: [&str; 8] = [
    "_JAVA_OPTIONS",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "CLASSPATH",
    "JAVA_HOME",
    "JRE_HOME",
    "JAVA_OPTIONS",
    "JAVA_ARGS",
];

/// Starts `command` without them. Call it before setting variables.
pub fn forget_leftovers(command: &mut std::process::Command) {
    for name in LEFTOVERS {
        command.env_remove(name);
    }
}

/// Those that there are, for the log.
pub fn leftovers() -> Vec<&'static str> {
    present(&|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

fn present(is_set: &dyn Fn(&str) -> bool) -> Vec<&'static str> {
    LEFTOVERS.into_iter().filter(|name| is_set(name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_set_is_named() {
        let set = present(&|name| ["JAVA_HOME", "_JAVA_OPTIONS", "HOME"].contains(&name));
        assert_eq!(set, ["_JAVA_OPTIONS", "JAVA_HOME"]);
    }

    #[test]
    fn a_java_starts_without_them_and_with_what_is_set_after() {
        let mut command = std::process::Command::new("java");
        command.env("JAVA_HOME", "/old").env("OTHER", "1");
        forget_leftovers(&mut command);
        command.env("CLASSPATH", "/game.jar");
        let given: Vec<_> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_str()?, value?.to_str()?)))
            .collect();
        assert_eq!(given, [("CLASSPATH", "/game.jar"), ("OTHER", "1")]);
        let gone = command.get_envs().filter(|(_, value)| value.is_none());
        assert_eq!(gone.count(), LEFTOVERS.len() - 1);
    }
}
