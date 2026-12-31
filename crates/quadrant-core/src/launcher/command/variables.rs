//! The variables that tell the game, its wrapper and the commands around it
//! what they belong to, under the names that other launchers have for them, so
//! that the same scripts work. The access token is in none of them.

use std::path::Path;

use crate::models::EnvVar;

/// The variables, which are also what `$NAME` and `${NAME}` stand for in what
/// the user typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variables(Vec<EnvVar>);

impl Variables {
    pub(super) fn new(known: Vec<(&str, String)>) -> Self {
        let known = known.into_iter().map(|(name, value)| EnvVar {
            name: name.to_string(),
            value,
        });
        Self(known.collect())
    }

    pub fn all(&self) -> &[EnvVar] {
        &self.0
    }

    /// These and `more`.
    pub fn with(&self, more: Vec<(&str, String)>) -> Self {
        let mut all = self.0.clone();
        all.extend(Self::new(more).0);
        Self(all)
    }

    fn get(&self, name: &str) -> Option<String> {
        let found = self.0.iter().find(|variable| variable.name == name);
        found.map(|variable| variable.value.clone())
    }

    /// Arguments for Java or the game, in which only these variables count.
    pub(super) fn fill(&self, arguments: &[String]) -> Vec<String> {
        let filled = arguments.iter();
        filled
            .map(|argument| expand(argument, &|name| self.get(name)))
            .collect()
    }

    /// The words of a command. `env` is what the user set for the game, and what
    /// is in neither comes from the environment that Quadrant has.
    ///
    /// What a shell gets stays as it was typed. It reads the variables by
    /// itself, and an instance can have the name of somebody else's modpack,
    /// which must not become a part of a script.
    pub fn fill_command(&self, words: &[String], env: &[EnvVar]) -> Vec<String> {
        let get = |name: &str| {
            let own = env.iter().find(|variable| variable.name == name);
            self.get(name)
                .or_else(|| own.map(|variable| variable.value.clone()))
                .or_else(|| {
                    let is_theirs = !is_quadrants(name);
                    is_theirs.then(|| std::env::var(name).ok()).flatten()
                })
        };
        let mut is_script = false;
        let words = words.iter();
        words
            .map(|word| {
                if is_script {
                    return word.clone();
                }
                let word = expand(word, &get);
                is_script = is_shell(&word);
                word
            })
            .collect()
    }
}

/// Whether a variable of the environment is only Quadrant's own. A developer's
/// have secrets in them.
pub fn is_quadrants(name: &str) -> bool {
    name.to_ascii_uppercase().starts_with("QUADRANT_") || name == "ETERNAL_API_TOKEN"
}

const SHELLS: [&str; 11] = [
    "sh",
    "bash",
    "zsh",
    "fish",
    "dash",
    "ksh",
    "ash",
    "busybox",
    "cmd",
    "powershell",
    "pwsh",
];

fn is_shell(word: &str) -> bool {
    let name = Path::new(word.rsplit(['/', '\\']).next().unwrap_or(word));
    let stem = name.file_stem().unwrap_or_default();
    SHELLS.iter().any(|shell| stem.eq_ignore_ascii_case(shell))
}

/// `text` with `$NAME` and `${NAME}` replaced where `get` knows the name. What
/// one stands for isn't looked at again.
fn expand(text: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let mut filled = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('$') {
        filled.push_str(before);
        let (name, following) = match after.strip_prefix('{') {
            Some(inner) => inner.split_once('}').unwrap_or(("", after)),
            None => {
                let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
                after.split_at(after.find(|c| !is_part(c)).unwrap_or(after.len()))
            }
        };
        let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        match is_name.then(|| get(name)).flatten() {
            Some(value) => {
                filled.push_str(&value);
                rest = following;
            }
            None => {
                filled.push('$');
                rest = after;
            }
        }
    }
    filled + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        crate::launcher::options::split_arguments(line).unwrap()
    }

    #[test]
    fn names_are_filled_in_after_the_line_was_split() {
        let variables = Variables::new(vec![
            ("INST_NAME", "My \"best\" $INST_ID".to_string()),
            ("INST_ID", "my-best".to_string()),
        ]);
        let env = [
            EnvVar {
                name: "MINE".to_string(),
                value: "own".to_string(),
            },
            EnvVar {
                name: "INST_ID".to_string(),
                value: "another".to_string(),
            },
        ];
        for (line, filled) in [
            (
                "backup.sh $INST_NAME",
                &["backup.sh", "My \"best\" $INST_ID"][..],
            ),
            (
                "a ${INST_ID}x $INST_IDx $INST_ID.zip",
                &["a", "my-bestx", "$INST_IDx", "my-best.zip"],
            ),
            ("a $MINE/${MINE}", &["a", "own/own"]),
            (
                "a $ ${ $1 ${} ${INST_ID $NOBODY_KNOWS_THIS $$INST_ID",
                &[
                    "a",
                    "$",
                    "${",
                    "$1",
                    "${}",
                    "${INST_ID",
                    "$NOBODY_KNOWS_THIS",
                    "$my-best",
                ],
            ),
        ] {
            assert_eq!(variables.fill_command(&words(line), &env), filled, "{line}");
        }
        let path = std::env::var("PATH").unwrap();
        assert_eq!(variables.fill_command(&words("$PATH"), &env), [path]);
        assert_eq!(
            variables.fill(&words("$PATH $MINE $INST_ID")),
            ["$PATH", "$MINE", "my-best"]
        );
    }

    #[test]
    fn a_name_never_becomes_a_part_of_a_script() {
        let variables = Variables::new(vec![("INST_NAME", "a; rm -rf /".to_string())]);
        for line in [
            "sh -c 'echo $INST_NAME'",
            "/usr/bin/env A=1 bash -c 'echo ${INST_NAME}'",
            r"C:\Windows\System32\cmd.exe /c $INST_NAME",
        ] {
            assert_eq!(variables.fill_command(&words(line), &[]), words(line));
        }
    }

    #[test]
    fn quadrants_own_secrets_are_nobodys() {
        for (name, is_ours) in [
            ("QUADRANT_API_KEY", true),
            ("quadrant_api_key", true),
            ("ETERNAL_API_TOKEN", true),
            ("HOME", false),
        ] {
            assert_eq!(is_quadrants(name), is_ours, "{name}");
        }
    }
}
