//! A Java that the user chose and that can't run the instance's Minecraft
//! version. The game ends at once then, with a message few understand, so it
//! isn't started, and nothing is downloaded for it.

use quadrant_core::{
    Result,
    launcher::{
        instance::Instance,
        java::{self, WrongJava},
        version::JavaRequirement,
    },
    models::JavaChoice,
};

use super::Launcher;

impl Launcher {
    pub(super) async fn wrong_java(
        &self,
        instance: &Instance,
        java: &JavaChoice,
    ) -> Result<Option<WrongJava>> {
        let wrong = java::misfit(self.shared(), &instance.minecraft_version, java).await?;
        // Another version of either is a new question.
        Ok(wrong.filter(|wrong| instance.accepted_java.as_ref() != Some(wrong)))
    }

    /// Has [`Self::play`] start the instance with this Java from now on.
    pub fn accept_java(&self, id: &str, wrong: WrongJava) -> Result<()> {
        self.edit(id, |instance| instance.accepted_java = Some(wrong))?;
        Ok(())
    }
}

/// What the log should say of the Java that a game runs with.
pub(super) fn warning(
    minecraft: &str,
    needed: &JavaRequirement,
    choice: &JavaChoice,
    major: u32,
) -> Option<String> {
    let made_for = needed.major;
    if !needed.accepts(major) {
        return Some(format!(
            "Minecraft {minecraft} is made for Java {made_for} and may not work with Java {major}"
        ));
    }
    let is_newer = major > made_for && !matches!(choice, JavaChoice::Automatic { .. });
    is_newer.then(|| {
        format!(
            "Minecraft {minecraft} is made for Java {made_for}. It runs with Java {major} too, \
             but some mods may not"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_java_that_is_too_new_is_only_a_warning_when_it_was_chosen() {
        let needed = |major| JavaRequirement {
            major,
            ..Default::default()
        };
        let chosen = |major| JavaChoice::Managed {
            major,
            vendor: Default::default(),
            version: None,
        };
        let said = |needs, java, major| warning("1.20.1", &needed(needs), &java, major);
        assert_eq!(said(17, chosen(17), 17), None);
        assert!(said(17, chosen(25), 25).unwrap().contains("some mods"));
        assert_eq!(said(16, JavaChoice::default(), 17), None);
        assert!(said(17, chosen(8), 8).unwrap().contains("may not work"));
    }
}
