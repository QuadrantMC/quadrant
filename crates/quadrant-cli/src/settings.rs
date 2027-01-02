use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::{account::quadrant_settings_sync::SettingsPull, settings};
use serde_json::Value;

use crate::{Ctx, config, output::Report};

/// Settings naming a folder Quadrant reads and writes in.
const FOLDER_KEYS: &[&str] = &[settings::MC_FOLDER.key, settings::PRISM_LAUNCHER_FOLDER.key];

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// List every stored setting.
    List,
    /// Print one setting.
    Get { key: String },
    /// Store a setting. JSON literals (true, 3, {"a":1}) are stored as JSON,
    /// anything else as text; a setting that holds text keeps holding text.
    Set { key: String, value: String },
    /// Remove a setting so its default applies again.
    Unset { key: String },
    /// Print the Minecraft folder, or change or reset it.
    McFolder {
        path: Option<PathBuf>,
        /// Go back to the platform's default Minecraft folder.
        #[arg(long, conflicts_with = "path")]
        reset: bool,
    },
    /// Upload synced settings to Quadrant ID.
    Push,
    /// Download synced settings from Quadrant ID when the cloud copy is newer.
    Pull,
}

pub async fn run(command: SettingsCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        SettingsCommand::List => {
            let settings: BTreeMap<_, _> = host.config_values()?.into_iter().collect();
            Report::new(&settings, |settings| {
                settings
                    .iter()
                    .map(|(key, value)| format!("{key} = {}", display_value(value)))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        SettingsCommand::Get { key } => {
            let value = host.get_config_value(&key)?.unwrap_or(Value::Null);
            Report::new(&value, display_value)
        }
        SettingsCommand::Set { key, value } => {
            let collects = key == settings::COLLECT_USER_DATA.key;
            if collects {
                // Checked before the write, so a build that can't send or
                // withdraw telemetry leaves the setting as it was.
                ctx.require_api_key()?;
            }
            #[cfg(feature = "launcher")]
            if key == settings::INSTANCES_FOLDER.key {
                bail!("`quadrantmc instance folder` changes it, which moves the instances too");
            }
            let value = if FOLDER_KEYS.contains(&key.as_str()) {
                folder_setting(Path::new(&value))?.into()
            } else {
                config::parse_value(&key, &value, host.get_config_value(&key)?.as_ref())
            };
            if settings::find(&key).is_some_and(|setting| !setting.accepts(&value)) {
                bail!("{key} can't be {}", display_value(&value));
            }
            host.set_config_value(&key, value.clone())?;
            if collects {
                // Telemetry is sent or withdrawn the moment the setting
                // changes, not on the next launch.
                if host.setting(&settings::COLLECT_USER_DATA)? {
                    host.send_telemetry().await?;
                } else {
                    host.remove_telemetry().await?;
                }
            }
            Ok(Report::message(format!(
                "{key} = {}",
                display_value(&value)
            )))
        }
        SettingsCommand::Unset { key } => {
            host.remove_config_value(&key)?;
            Ok(Report::message(format!("Removed {key}.")))
        }
        SettingsCommand::McFolder { path, reset } => {
            let new_folder = if reset {
                Some(
                    quadrant_core::config::get_mc_folder()?
                        .ok_or_else(|| anyhow!("no default Minecraft folder on this system"))?
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                path.as_deref().map(folder_setting).transpose()?
            };
            if let Some(folder) = new_folder {
                host.change_settings(|values| settings::MC_FOLDER.write(values, folder))?;
            }
            let folder = host.get_minecraft_folder()?;
            Report::new(&folder, |folder| folder.display().to_string())
        }
        SettingsCommand::Push => {
            ctx.require_account_build()?;
            host.submit_quadrant_settings().await?;
            Ok(Report::message("Uploaded settings."))
        }
        SettingsCommand::Pull => {
            ctx.require_account_build()?;
            let (outcome, message) = match host.get_quadrant_settings().await? {
                SettingsPull::UpToDate => ("upToDate", "Settings are already up to date."),
                SettingsPull::Applied => ("applied", "Applied the cloud settings."),
                SettingsPull::LocalNewer => (
                    "localNewer",
                    "The settings on this computer are newer; nothing was pulled.",
                ),
                SettingsPull::NoRemote => ("noRemote", "This account has no cloud settings yet."),
            };
            Report::new(&outcome, |_| message.to_string())
        }
    }
}

/// A folder setting has to name a folder that exists. It is stored absolute,
/// so it means the same whatever folder the app or the CLI runs from.
fn folder_setting(raw: &Path) -> Result<String> {
    if raw.to_string_lossy().trim().is_empty() {
        bail!("the folder path is empty");
    }
    let folder = std::path::absolute(raw)?;
    if !folder.is_dir() {
        bail!("{} is not an existing folder", folder.display());
    }
    Ok(folder.to_string_lossy().into_owned())
}

/// Strings print bare, everything else as compact JSON.
fn display_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "(unset)".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn folder_settings_must_name_an_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let set = |folder: &Path| PathBuf::from(folder_setting(folder).unwrap());
        assert_eq!(set(dir.path()), dir.path());
        assert!(set(Path::new(".")).is_absolute());

        let file = dir.path().join("file.txt");
        std::fs::write(&file, "").unwrap();
        for bad in [
            Path::new(""),
            Path::new("  "),
            &file,
            &dir.path().join("missing"),
        ] {
            assert!(folder_setting(bad).is_err(), "{}", bad.display());
        }
    }

    fn ctx(dir: &Path) -> Ctx {
        let mut options = quadrant_host::QuadrantHostOptions::new(dir.to_path_buf(), "", "", "");
        // One address holds for the whole process, so without it the other tests
        // would ask the real server.
        options.api_base_url = Some(crate::NO_API.to_string());
        Ctx {
            host: quadrant_host::QuadrantHost::new(options).unwrap(),
            out: crate::output::Output {
                json: false,
                quiet: true,
                remarks: None,
            },
        }
    }

    async fn set(ctx: &Ctx, key: &str, value: &str) -> Result<Report> {
        let command = SettingsCommand::Set {
            key: key.to_string(),
            value: value.to_string(),
        };
        run(command, ctx).await
    }

    #[tokio::test]
    async fn a_value_a_setting_cant_have_is_refused_and_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let stored = |key| ctx.host.get_config_value(key).unwrap();
        for (key, value) in [
            ("uiScale", "10"),
            ("uiScale", "big"),
            ("cacheKeepAlive", "0"),
            ("cacheKeepAlive", "1.5"),
            ("modrinth", "yes"),
            ("lastPage", "-1"),
            ("channel", "nightly"),
            ("channel", "true"),
            ("lastSettingsUpdated", "yesterday"),
        ] {
            let before = stored(key);
            let error = set(&ctx, key, value).await.err();
            let error = error.unwrap_or_else(|| panic!("{key} took {value}"));
            assert!(error.to_string().contains(key), "{error}");
            assert!(error.to_string().contains(value), "{error}");
            assert_eq!(stored(key), before, "{key} {value}");
        }

        // A value of another type, as an older version took it, can be put right.
        let wrong = "nativeDecorations";
        ctx.host.set_config_value(wrong, json!("yes")).unwrap();
        for (key, value, kept) in [
            (wrong, "true", json!(true)),
            ("uiScale", "110.5", json!(110.5)),
            ("cacheKeepAlive", "7", json!(7)),
            ("modrinth", "false", json!(false)),
            ("channel", "preview", json!("preview")),
            ("of-another-version", "1", json!(1)),
        ] {
            set(&ctx, key, value).await.unwrap();
            assert_eq!(stored(key), Some(kept), "{key}");
        }
    }

    #[tokio::test]
    async fn collect_user_data_stays_unchanged_without_an_api_key() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx(dir.path());
        let before = ctx.host.setting(&settings::COLLECT_USER_DATA).unwrap();
        let error = set(&ctx, "collectUserData", &(!before).to_string()).await;
        let error = error.err().unwrap();
        assert!(error.to_string().contains("QUADRANT_API_KEY"), "{error}");
        assert_eq!(
            ctx.host.setting(&settings::COLLECT_USER_DATA).unwrap(),
            before
        );
    }
}
