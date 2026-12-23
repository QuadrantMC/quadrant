//! Mods uploaded to Quadrant: the account's own files, and a modpack's jars
//! that no provider publishes, which an upload adds to the modpack.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use quadrant_core::{
    account::mod_uploads::{LimitReason, ModUploads, UnknownModFile, UploadBlocker, UploadOutcome},
    models::ModSource,
};

use crate::{
    Ctx, args,
    content::format_size,
    output::{Report, confirm, table},
};

#[derive(Debug, Subcommand)]
pub enum UploadsCommand {
    /// List the files you uploaded and how much of your limits they take.
    List,
    /// List a modpack's files that it doesn't track, and which of them can be
    /// uploaded.
    Unknown { modpack: String },
    /// Upload one of those files and add it to the modpack. Anyone who has the
    /// link can download it.
    Add {
        modpack: String,
        /// File name, as `quadrantmc uploads unknown` shows it.
        file: String,
        /// Use someone else's copy without asking when the file doesn't fit
        /// your limits.
        #[arg(long, short)]
        yes: bool,
    },
    /// Delete one of your uploads.
    Delete {
        /// Upload id, as `quadrantmc uploads list` shows it.
        id: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: UploadsCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        UploadsCommand::List => {
            ctx.require_account_build()?;
            Report::new(&host.account().get_mod_uploads().await?, describe_uploads)
        }
        UploadsCommand::Unknown { modpack } => {
            let mut unknown = host.list_unknown_mods(modpack.clone()).await?;
            unknown
                .files
                .sort_by(|left, right| left.file_name.cmp(&right.file_name));
            if unknown.provider_check_failed {
                ctx.out.warn(
                    "Couldn't check whether these files are on Modrinth or CurseForge. An upload checks again.",
                );
            }
            if unknown.files.iter().any(|file| !file.matches.is_empty()) {
                ctx.out.note(
                    "`quadrantmc modpack identify` shows how to add the published ones instead.",
                );
            }
            Report::new(&unknown, |unknown| {
                let rows: Vec<[String; 3]> = unknown
                    .files
                    .iter()
                    .map(|file| {
                        [
                            file.file_name.clone(),
                            format_size(file.size),
                            upload_status(file),
                        ]
                    })
                    .collect();
                if rows.is_empty() {
                    format!("{modpack} tracks every file in it.")
                } else {
                    table(&rows)
                }
            })
        }
        UploadsCommand::Add { modpack, file, yes } => {
            ctx.require_account_build()?;
            let upload =
                |use_existing| host.upload_unknown_mod(modpack.clone(), file.clone(), use_existing);
            let outcome = match upload(yes).await? {
                UploadOutcome::ExistingCopyAvailable { reason } => {
                    let question = format!(
                        "{} Someone else uploaded this exact file and can delete their copy at any time. Use it in {modpack}?",
                        limit_text(reason)
                    );
                    confirm(&question, false)?;
                    upload(true).await?
                }
                outcome => outcome,
            };
            report_added(&outcome, &file, &modpack)
        }
        UploadsCommand::Delete { id, yes } => {
            ctx.require_account_build()?;
            confirm(
                &format!(
                    "Delete the upload {id}? Modpacks that use it can't download it anymore, unless someone else uploaded it too."
                ),
                yes,
            )?;
            host.account().delete_mod_upload(&id).await?;
            Ok(Report::message(format!("Deleted {id}.")))
        }
    }
}

fn describe_uploads(uploads: &ModUploads) -> String {
    let (usage, limits) = (&uploads.usage, &uploads.limits);
    let mut text = if uploads.can_upload {
        format!(
            "{} of {} files, {} of {} used, up to {} per file",
            usage.file_count,
            limits.max_file_count,
            format_size(usage.total_size),
            format_size(limits.max_total_size),
            format_size(limits.max_file_size)
        )
    } else {
        "Your account can't upload mods.".to_string()
    };
    let rows: Vec<[String; 4]> = uploads
        .files
        .iter()
        .map(|file| {
            [
                file.file_name.clone(),
                file.id.clone(),
                format_size(file.size),
                file.download_url.clone(),
            ]
        })
        .collect();
    if !rows.is_empty() {
        text.push_str("\n\n");
        text.push_str(&table(&rows));
    }
    text
}

/// Whether an unknown file can be uploaded, or what to do with it instead.
fn upload_status(file: &UnknownModFile) -> String {
    let names = |sources: Vec<&ModSource>| {
        let mut names: Vec<_> = sources.into_iter().map(args::source_name).collect();
        names.dedup();
        names.join(" and ")
    };
    match &file.blocker {
        Some(UploadBlocker::BadName) => {
            "can't be uploaded: this name doesn't work on every system".to_string()
        }
        Some(UploadBlocker::NotAJar) => "can't be uploaded: not a jar file".to_string(),
        Some(UploadBlocker::AlreadyInPack { name }) => format!("already in the modpack as {name}"),
        None if !file.matches.is_empty() => format!(
            "published on {}",
            names(file.matches.iter().map(|found| &found.source).collect())
        ),
        None if !file.barred_on.is_empty() => format!(
            "can't be uploaded: published on {}, and its author doesn't let other apps download it",
            names(file.barred_on.iter().collect())
        ),
        None => "can be uploaded".to_string(),
    }
}

fn limit_text(reason: LimitReason) -> &'static str {
    match reason {
        LimitReason::TooLarge => "This file is larger than your upload limit.",
        LimitReason::FileCount => "You've reached your file limit.",
        LimitReason::Storage => "This file doesn't fit in your storage limit.",
    }
}

fn report_added(outcome: &UploadOutcome, file: &str, modpack: &str) -> Result<Report> {
    let text = match outcome {
        UploadOutcome::Uploaded { .. } => format!("Uploaded {file} and added it to {modpack}."),
        UploadOutcome::AlreadyOwned { .. } => {
            format!("Added {file} to {modpack}. You had uploaded it before.")
        }
        UploadOutcome::ReferencedExisting { .. } => {
            format!("Added someone else's copy of {file} to {modpack}.")
        }
        UploadOutcome::AlreadyInPack { name } => {
            format!("{modpack} already has this file as {name}.")
        }
        UploadOutcome::ExistingCopyAvailable { reason } | UploadOutcome::Refused { reason } => {
            let failure = anyhow!("{file} wasn't uploaded. {}", limit_text(*reason));
            return Ok(Report::new(outcome, |_| String::new())?.failing_with(Some(failure)));
        }
    };
    Report::new(outcome, |_| text)
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        account::mod_uploads::{ModUpload, UploadLimits, UploadUsage},
        models::{InstalledMod, ModLoader},
    };
    use quadrant_host::{QuadrantHost, QuadrantHostOptions};
    use serde_json::json;

    use super::*;
    use crate::output::Output;

    const QUIET: Output = Output {
        json: false,
        quiet: true,
    };

    /// A build without credentials, so nothing here can reach an account.
    fn ctx(dir: &tempfile::TempDir) -> Ctx {
        let mut options = QuadrantHostOptions::new(dir.path().join("data"), "", "", "");
        options.mc_folder = Some(dir.path().join("mc"));
        let host = QuadrantHost::new(options).unwrap();
        for provider in ["modrinth", "curseforge"] {
            host.set_config_value(provider, json!(false)).unwrap();
        }
        Ctx { host, out: QUIET }
    }

    fn text(report: &Report) -> String {
        report.rendered(false).unwrap().unwrap_or_default()
    }

    fn file(blocker: Option<UploadBlocker>) -> UnknownModFile {
        UnknownModFile {
            file_name: "mine.jar".to_string(),
            size: 10,
            sha512: "ab".to_string(),
            blocker,
            matches: Vec::new(),
            barred_on: Vec::new(),
        }
    }

    #[tokio::test]
    async fn unknown_lists_the_files_a_modpack_does_not_track() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(&dir);
        ctx.host
            .create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        let unknown = || {
            run(
                UploadsCommand::Unknown {
                    modpack: "Pack".to_string(),
                },
                &ctx,
            )
        };
        let all_known = unknown().await.unwrap();
        assert_eq!(text(&all_known), "Pack tracks every file in it.");

        let folder = ctx.host.get_modpacks_folder().unwrap().join("Pack");
        std::fs::write(folder.join("notes.jar"), "not a zip archive").unwrap();

        let listed = unknown().await.unwrap();
        assert_eq!(
            text(&listed),
            "notes.jar  17 B  can't be uploaded: not a jar file"
        );
        let json = listed.rendered(true).unwrap().unwrap();
        assert!(json.contains(r#""kind": "notAJar""#), "{json}");
    }

    #[tokio::test]
    async fn account_commands_name_the_credentials_a_build_lacks() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(&dir);
        for command in [
            UploadsCommand::List,
            UploadsCommand::Add {
                modpack: "Pack".to_string(),
                file: "mine.jar".to_string(),
                yes: true,
            },
            UploadsCommand::Delete {
                id: "upload-1".to_string(),
                yes: true,
            },
        ] {
            let error = run(command, &ctx).await.err().unwrap().to_string();
            assert!(error.contains("QUADRANT_OAUTH2_CLIENT_ID"), "{error}");
        }
    }

    #[test]
    fn a_file_shows_whether_it_can_be_uploaded_or_where_it_is_published() {
        assert_eq!(upload_status(&file(None)), "can be uploaded");
        assert_eq!(
            upload_status(&file(Some(UploadBlocker::AlreadyInPack {
                name: "Sodium".to_string()
            }))),
            "already in the modpack as Sodium"
        );

        let found = |source| InstalledMod::minimal("id".to_string(), source, String::new());
        let mut published = file(None);
        published.matches = vec![
            found(ModSource::Modrinth),
            found(ModSource::CurseForge),
            found(ModSource::CurseForge),
        ];
        assert_eq!(
            upload_status(&published),
            "published on modrinth and curseforge"
        );

        let mut barred = file(None);
        barred.barred_on = vec![ModSource::CurseForge];
        assert!(upload_status(&barred).contains("can't be uploaded: published on curseforge"));
    }

    #[test]
    fn a_list_shows_each_upload_with_its_id_and_the_limits() {
        let mut uploads = ModUploads {
            can_upload: true,
            limits: UploadLimits {
                max_file_size: 50 * 1024 * 1024,
                max_file_count: 25,
                max_total_size: 100 * 1024 * 1024,
            },
            usage: UploadUsage {
                file_count: 1,
                total_size: 2048,
            },
            files: vec![ModUpload {
                id: "upload-1".to_string(),
                sha512: "ab".to_string(),
                size: 2048,
                file_name: "mine.jar".to_string(),
                created_at: "2026-12-18T00:00:00Z".to_string(),
                download_url: "https://example.com/mine.jar".to_string(),
            }],
        };
        assert_eq!(
            describe_uploads(&uploads),
            "1 of 25 files, 2.0 KB of 100.0 MB used, up to 50.0 MB per file\n\n\
             mine.jar  upload-1  2.0 KB  https://example.com/mine.jar"
        );

        // What was uploaded before can still be deleted, and that takes the id.
        uploads.can_upload = false;
        assert_eq!(
            describe_uploads(&uploads),
            "Your account can't upload mods.\n\n\
             mine.jar  upload-1  2.0 KB  https://example.com/mine.jar"
        );

        uploads.files.clear();
        assert_eq!(
            describe_uploads(&uploads),
            "Your account can't upload mods."
        );
    }

    #[test]
    fn a_file_over_a_limit_fails_the_command_and_one_in_the_modpack_does_not() {
        let refused = UploadOutcome::Refused {
            reason: LimitReason::Storage,
        };
        let report = report_added(&refused, "mine.jar", "Pack").unwrap();
        let json = report.rendered(true).unwrap().unwrap();
        assert!(json.contains(r#""reason": "storage""#), "{json}");
        assert_eq!(text(&report), "");
        assert_eq!(
            QUIET.print(report).unwrap_err().to_string(),
            "mine.jar wasn't uploaded. This file doesn't fit in your storage limit."
        );

        let present = UploadOutcome::AlreadyInPack {
            name: "Sodium".to_string(),
        };
        let report = report_added(&present, "mine.jar", "Pack").unwrap();
        assert_eq!(text(&report), "Pack already has this file as Sodium.");
        assert!(QUIET.print(report).is_ok());
    }
}
