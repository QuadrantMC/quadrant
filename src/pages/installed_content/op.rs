//! Copying and deleting resource packs and shader packs.

use std::mem::discriminant;

use gpui::{App, SharedString};
use quadrant_host::QuadrantHost;

use super::model::{Control, SectionFiles, SectionRef};
use crate::{
    i18n::{t_count, t_with},
    ops,
    snackbar::{self, SnackbarKind},
};

/// A copy or delete.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Copy {
        control: Control,
        to: String,
        to_title: SharedString,
        groups: Vec<SectionFiles>,
    },
    Delete {
        control: Control,
        groups: Vec<SectionFiles>,
    },
}

impl ops::Op for Op {
    /// How many files it touched.
    type Done = usize;

    /// A section is read or written by one op at a time.
    fn waits_for(&self, running: &Self) -> bool {
        let theirs = running.sections();
        self.sections()
            .iter()
            .any(|section| theirs.contains(section))
    }

    fn same(&self, running: &Self) -> bool {
        discriminant(self) == discriminant(running) && self.control() == running.control()
    }

    /// Runs one host call per group, in order, stopping at the first failure.
    async fn perform(self, host: QuadrantHost) -> anyhow::Result<usize> {
        let mut done = 0;
        match self {
            Op::Copy { to, groups, .. } => {
                for group in groups {
                    done += host
                        .copy_content(
                            &group.section.location,
                            &to,
                            group.section.mod_type,
                            group.file_names,
                        )
                        .await?;
                }
            }
            Op::Delete { groups, .. } => {
                for group in groups {
                    let deleted = host.delete_content(
                        &group.section.location,
                        group.section.mod_type,
                        group.file_names,
                    );
                    done += deleted.await?.len();
                }
            }
        }
        Ok(done)
    }

    fn ended(&self, result: &Result<usize, SharedString>, cx: &mut App) {
        let (kind, text) = match result {
            Ok(done) => (SnackbarKind::Success, self.done_text(*done)),
            Err(error) => (SnackbarKind::Error, error.clone()),
        };
        snackbar::show(cx, kind, text);
    }
}

impl Op {
    pub fn groups(&self) -> &[SectionFiles] {
        match self {
            Op::Copy { groups, .. } | Op::Delete { groups, .. } => groups,
        }
    }

    /// The sections it reads or writes.
    pub fn sections(&self) -> Vec<SectionRef> {
        let mut sections: Vec<_> = self
            .groups()
            .iter()
            .map(|group| group.section.clone())
            .collect();
        if let Op::Copy { to, groups, .. } = self {
            sections.extend(groups.iter().map(|group| SectionRef {
                location: to.clone(),
                mod_type: group.section.mod_type,
            }));
        }
        sections
    }

    pub fn control(&self) -> &Control {
        match self {
            Op::Copy { control, .. } | Op::Delete { control, .. } => control,
        }
    }

    fn done_text(&self, done: usize) -> SharedString {
        match self {
            Op::Copy { to_title, .. } => {
                t_count("installedContentCopied", done, &[("name", to_title)])
            }
            Op::Delete { groups, .. } => match groups.as_slice() {
                [only] if only.file_names.len() == 1 => {
                    t_with("installedContentDeleted", &[("file", &only.file_names[0])])
                }
                _ => t_count("installedContentDeletedCount", done, &[]),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ops::Op as _,
        pages::installed_content::model::{copy_targets, location_title},
    };
    use quadrant_core::models::ModType;
    use quadrant_host::QuadrantHostOptions;

    #[test]
    fn an_op_waits_only_for_the_sections_it_touches() {
        let packs = ModType::ResourcePack;
        let delete = |location: &str, mod_type, name: &str| Op::Delete {
            control: Control::Selection,
            groups: vec![SectionFiles::of(location, mod_type, &[name])],
        };
        let copy = Op::Copy {
            control: Control::Selection,
            to: "prism:one".into(),
            to_title: "One".into(),
            groups: vec![SectionFiles::of("minecraft", packs, &["a.zip"])],
        };
        assert!(delete("minecraft", packs, "b.zip").waits_for(&copy));
        assert!(delete("prism:one", packs, "b.zip").waits_for(&copy));
        assert!(!delete("prism:two", packs, "b.zip").waits_for(&copy));
        assert!(!delete("minecraft", ModType::ShaderPack, "s.zip").waits_for(&copy));
    }

    #[test]
    fn done_texts_count_and_name() {
        let one = Op::Delete {
            control: Control::Selection,
            groups: vec![SectionFiles::of(
                "minecraft",
                ModType::ShaderPack,
                &["s.zip"],
            )],
        };
        assert_eq!(one.done_text(1), "Deleted s.zip");
        let copy = Op::Copy {
            control: Control::Selection,
            to: "prism:one".into(),
            to_title: "One".into(),
            groups: Vec::new(),
        };
        assert_eq!(copy.done_text(2), "Copied 2 packs to One");
    }

    /// Copies and deletes through the host between a throwaway Minecraft
    /// folder and a throwaway Prism Launcher instance.
    #[test]
    fn ops_copy_and_delete_packs() {
        let temp = tempfile::tempdir().unwrap();
        let mc = temp.path().join("mc");
        let packs = mc.join("resourcepacks");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("a.zip"), "a").unwrap();
        std::fs::write(packs.join("b.zip"), "b").unwrap();
        let prism = temp.path().join("prism");
        let instance = prism.join("instances").join("survival");
        std::fs::create_dir_all(instance.join("minecraft")).unwrap();
        std::fs::write(
            instance.join("instance.cfg"),
            "[General]
name=Survival
",
        )
        .unwrap();
        std::fs::write(
            instance.join("mmc-pack.json"),
            r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#,
        )
        .unwrap();
        let mut options = QuadrantHostOptions::new(temp.path().join("data"), "", "", "");
        options.mc_folder = Some(mc.clone());
        options.keyring_service_name = "quadrant-gpui-tests".into();
        let host = QuadrantHost::new(options).unwrap();
        // Never the real Prism Launcher folder.
        host.set_config_value("prismLauncherFolder", prism.to_string_lossy().into())
            .unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let run = |op: Op| runtime.block_on(op.perform(host.clone()));

        let listed = host.get_installed_content(true).unwrap();
        let ids: Vec<_> = listed.iter().map(|location| location.id.as_str()).collect();
        assert_eq!(ids, ["minecraft", "prism:survival"]);
        assert_eq!(location_title(&listed[1]), "Survival");

        let selection = [SectionFiles::of(
            "minecraft",
            ModType::ResourcePack,
            &["a.zip", "b.zip"],
        )];
        let target = copy_targets(&listed, &selection).remove(0);
        assert_eq!(target.count(), 2);
        let copied = run(Op::Copy {
            control: Control::Selection,
            to: target.location,
            to_title: target.title,
            groups: target.groups,
        })
        .unwrap();
        assert_eq!(copied, 2);
        assert!(instance.join("minecraft/resourcepacks/b.zip").is_file());
        let listed = host.get_installed_content(true).unwrap();
        assert_eq!(copy_targets(&listed, &selection)[0].count(), 0);

        let deleted = run(Op::Delete {
            control: Control::Selection,
            groups: selection.to_vec(),
        })
        .unwrap();
        assert_eq!(deleted, 2);
        assert!(!packs.join("a.zip").exists());
        assert!(instance.join("minecraft/resourcepacks/a.zip").is_file());
        let again = run(Op::Delete {
            control: Control::Selection,
            groups: vec![SectionFiles::of(
                "minecraft",
                ModType::ResourcePack,
                &["a.zip"],
            )],
        });
        assert_eq!(again.unwrap(), 0, "deleting what is gone is a no-op");
    }
}
