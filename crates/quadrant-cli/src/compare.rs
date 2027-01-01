//! `modpack compare`: what another modpack has that one of yours doesn't.

use std::path::PathBuf;

use anyhow::{Result, anyhow};
use clap::Args;
use quadrant_core::{compare::Comparison, links::parse_share_code, modpacks::diff::ChangedMod};
use quadrant_host::PackRef;

use crate::{
    Ctx, args,
    look::table,
    modpack::{file_name, find_modpack},
    output::Report,
    pack_files::until_interrupted,
};

#[derive(Debug, Args)]
pub struct CompareArgs {
    modpack: String,
    #[command(flatten)]
    other: Other,
}

/// The modpack it is compared with.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
struct Other {
    /// Another modpack on this computer.
    #[arg(value_name = "OTHER")]
    local: Option<String>,
    /// One behind a Quadrant Share code or link, without spending a use.
    #[arg(long, value_name = "CODE")]
    code: Option<String>,
    /// One in a file: a .mrpack, a CurseForge .zip or an export of Quadrant's.
    #[arg(long, value_name = "FILE")]
    file: Option<PathBuf>,
    /// One in Quadrant Sync, by the id that `sync list` shows.
    #[arg(long, value_name = "ID")]
    synced: Option<String>,
}

impl Other {
    async fn find(self, ctx: &Ctx) -> Result<PackRef> {
        let Self {
            local,
            code,
            file,
            synced,
        } = self;
        if let Some(name) = local {
            find_modpack(&ctx.host, &name).await?;
            return Ok(PackRef::Local(name));
        }
        if let Some(code) = code {
            ctx.require_api_key()?;
            let code = parse_share_code(&code).ok_or_else(|| anyhow!("{code} is no share code"))?;
            return Ok(PackRef::Shared(code));
        }
        if let Some(file) = file {
            return Ok(PackRef::File(std::path::absolute(file)?));
        }
        ctx.require_account_build()?;
        Ok(PackRef::Synced(synced.unwrap_or_default()))
    }
}

pub async fn compare(ctx: &Ctx, request: CompareArgs) -> Result<Report> {
    let host = &ctx.host;
    find_modpack(host, &request.modpack).await?;
    let other = request.other.find(ctx).await?;
    let mine = PackRef::Local(request.modpack);
    let compared = until_interrupted(host.compare_modpacks(&mine, &other)).await?;
    Report::new(&compared, describe)
}

fn describe(compared: &Comparison) -> String {
    let (from, to, diff) = (&compared.from, &compared.to, &compared.diff);
    let about = [from, to].map(|pack| {
        [
            pack.name.clone(),
            pack.version.clone(),
            pack.mod_loader.to_string(),
        ]
    });
    let mut parts = vec![table(["Modpack", "Minecraft", "Loader"], &about)];
    for (name, mods) in [(&to.name, &diff.added), (&from.name, &diff.removed)] {
        if mods.is_empty() {
            continue;
        }
        let rows: Vec<_> = mods
            .iter()
            .map(|entry| {
                [
                    entry.display_name().to_string(),
                    entry.id.clone(),
                    args::source_name(&entry.source).to_string(),
                    file_name(&entry.download_url),
                ]
            })
            .collect();
        parts.push(format!(
            "Only in {name}: {}\n{}",
            rows.len(),
            table(["Name", "ID", "From", "File"], &rows)
        ));
    }
    if !diff.changed.is_empty() {
        let rows: Vec<_> = diff.changed.iter().map(changed).collect();
        parts.push(format!(
            "Different: {}\n{}",
            rows.len(),
            table(["Name", "Files", "State"], &rows)
        ));
    }
    let same = diff.same;
    parts.push(if diff.is_empty() {
        "Nothing is different.".to_string()
    } else {
        format!("The same: {same}")
    });
    if compared.unlisted > 0 {
        parts.push(format!(
            "Files that there is nothing to compare by: {}",
            compared.unlisted
        ));
    }
    parts.join("\n\n")
}

fn changed(changed: &ChangedMod) -> [String; 3] {
    let files = match changed.other_file {
        true => format!(
            "{} -> {}",
            file_name(&changed.from.download_url),
            file_name(&changed.to.download_url)
        ),
        false => String::new(),
    };
    let state = match &changed.is_off {
        Some(state) if state.to => "on -> off",
        Some(_) => "off -> on",
        None => "",
    };
    [
        changed.to.display_name().to_string(),
        files,
        state.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource};

    use super::*;

    #[derive(Parser)]
    struct Typed {
        #[command(flatten)]
        args: CompareArgs,
    }

    fn typed(words: &[&str]) -> Result<CompareArgs, clap::Error> {
        Typed::try_parse_from([&["it"], words].concat()).map(|typed| typed.args)
    }

    #[test]
    fn there_is_one_other_modpack() {
        assert!(typed(&["Mine"]).is_err());
        assert!(typed(&["Mine", "Theirs", "--code", "1234567"]).is_err());
        assert!(typed(&["Mine", "--code", "1234567", "--file", "a"]).is_err());
        for other in [
            &["Theirs"][..],
            &["--code", "1234567"],
            &["--file", "a.mrpack"],
            &["--synced", "id"],
        ] {
            typed(&[&["Mine"], other].concat()).unwrap();
        }
    }

    #[tokio::test]
    async fn two_modpacks_here_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        for (pack, version) in [("Mine", "1.20.1"), ("Theirs", "1.21.1")] {
            ctx.host
                .create_modpack(pack.to_string(), version.to_string(), ModLoader::Fabric)
                .await
                .unwrap();
        }
        for (pack, id, version) in [
            ("Mine", "both", 1),
            ("Theirs", "both", 2),
            ("Theirs", "new", 1),
        ] {
            let entry = InstalledMod::minimal(
                id.to_string(),
                ModSource::Online,
                format!("https://files.example.com/{id}-{version}.jar"),
            );
            let entry = InstalledMod {
                name: id.to_uppercase(),
                ..entry
            };
            ctx.host.register_mod(entry, pack.into()).await.unwrap();
        }
        let report = compare(&ctx, typed(&["Mine", "Theirs"]).unwrap()).await;
        assert_eq!(
            report.unwrap().rendered(false).unwrap().unwrap(),
            "Mine\t1.20.1\tFabric\nTheirs\t1.21.1\tFabric\n\n\
             Only in Theirs: 1\nNEW\tnew\tonline\tnew-1.jar\n\n\
             Different: 1\nBOTH\tboth-1.jar -> both-2.jar\t\n\nThe same: 0"
        );
        let gone = compare(&ctx, typed(&["Mine", "gone"]).unwrap()).await;
        assert!(gone.is_err());
    }
}
