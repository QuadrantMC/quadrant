use anyhow::{Result, bail};
use clap::Subcommand;
use quadrant_host::QuadrantHost;

use crate::{Ctx, content::note_absent, look::table, output::Report};

#[derive(Debug, Subcommand)]
pub enum PrismCommand {
    /// List Prism Launcher instances (needs the prismLauncher setting on).
    List,
    /// Show what applying a modpack would change about each instance.
    Plan { modpack: String },
    /// Link an instance to a modpack and match its version and loader.
    Apply { modpack: String, instance: String },
    /// Give an instance its own mods folder and components back.
    Detach { instance: String },
}

const DISABLED: &str =
    "Prism Launcher support is off; turn it on with `quadrantmc settings set prismLauncher true`.";

const LAUNCHER_ONLY: &str = "You only play in Quadrant; bring Minecraft Launcher and Prism \
     Launcher back with `quadrantmc settings set launcherOnly false`.";

/// Says how to get another launcher back while there is none.
pub fn require_others(host: &QuadrantHost) -> Result<()> {
    if host.other_launchers()?.is_none() {
        bail!(LAUNCHER_ONLY);
    }
    Ok(())
}

pub async fn run(command: PrismCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    // The host reports a disabled feature as a refused request, which reads
    // like a sign-in problem, so say what is actually off.
    let others = host.other_launchers()?;
    if !others.prism {
        let why = if others.is_none() {
            LAUNCHER_ONLY
        } else {
            DISABLED
        };
        match command {
            PrismCommand::List | PrismCommand::Plan { .. } => ctx.out.note(why),
            PrismCommand::Apply { .. } | PrismCommand::Detach { .. } => bail!(why),
        }
    }
    match command {
        PrismCommand::List => {
            let instances = host.get_prism_instances()?;
            Report::new(&instances, |instances| {
                let rows: Vec<[String; 5]> = instances
                    .iter()
                    .map(|instance| {
                        [
                            instance.id.clone(),
                            instance.name.clone(),
                            instance.minecraft_version.clone().unwrap_or_default(),
                            instance.mod_loader.to_string(),
                            instance
                                .applied_modpack
                                .as_ref()
                                .map(|modpack| format!("-> {modpack}"))
                                .unwrap_or_default(),
                        ]
                    })
                    .collect();
                table(["ID", "Name", "Minecraft", "Loader", "Modpack"], &rows)
            })
        }
        PrismCommand::Plan { modpack } => {
            let plans = host.get_prism_sync_plans(modpack).await?;
            Report::new(&plans, |plans| {
                let rows: Vec<[String; 3]> = plans
                    .iter()
                    .map(|plan| {
                        [
                            plan.instance_id.clone(),
                            plan.minecraft_version
                                .as_ref()
                                .map(|version| format!("Minecraft -> {version}"))
                                .unwrap_or_else(|| "Minecraft unchanged".to_string()),
                            plan.mod_loader
                                .map(|loader| format!("loader -> {loader}"))
                                .unwrap_or_else(|| "loader unchanged".to_string()),
                        ]
                    })
                    .collect();
                table(["ID", "Minecraft", "Loader"], &rows)
            })
        }
        PrismCommand::Apply { modpack, instance } => {
            host.apply_modpack_to_prism_instance(modpack.clone(), instance.clone())
                .await?;
            note_absent(ctx, &modpack).await;
            Ok(Report::message(format!("Linked {instance} to {modpack}.")))
        }
        PrismCommand::Detach { instance } => {
            host.detach_prism_instance(instance.clone())?;
            Ok(Report::message(format!("Detached {instance}.")))
        }
    }
}

#[cfg(all(test, feature = "launcher"))]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::modpack::{self, ModpackCommand};

    async fn refusal(command: impl Future<Output = Result<Report>>) -> String {
        match command.await {
            Ok(_) => panic!("that needs another launcher"),
            Err(error) => error.to_string(),
        }
    }

    #[tokio::test]
    async fn without_another_launcher_a_modpack_goes_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("mc/modpacks/Pack");
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = json!({
            "modConfigVersion": "2", "name": "Pack", "version": "1.21.1",
            "modLoader": "Fabric", "mods": [],
        });
        std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
        let apply = || ModpackCommand::Apply {
            name: "Pack".into(),
        };
        let link = || PrismCommand::Apply {
            modpack: "Pack".into(),
            instance: "survival".into(),
        };

        let ctx = Ctx::in_dir(dir.path());
        ctx.host
            .set_config_value("launcherOnly", true.into())
            .unwrap();
        for refusal in [
            refusal(modpack::run(apply(), &ctx)).await,
            refusal(modpack::run(ModpackCommand::Clear, &ctx)).await,
            refusal(run(link(), &ctx)).await,
        ] {
            assert!(refusal.contains("launcherOnly false"), "{refusal}");
        }
        let listed = run(PrismCommand::List, &ctx).await.unwrap();
        assert_eq!(listed.rendered(false).unwrap().unwrap_or_default(), "");
        assert!(!dir.path().join("mc/mods").exists());

        // Hidden, the launcher is no way out of the others.
        let ctx = Ctx::showing(&[], dir.path());
        modpack::run(apply(), &ctx).await.unwrap();
        assert!(dir.path().join("mc/mods").exists());
    }
}
