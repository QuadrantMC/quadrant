//! The mods and packs the user likes: keeping them, and adding several to a
//! modpack at once.

use anyhow::{Result, anyhow, bail};
use chrono::Utc;
use clap::{Args, Subcommand};
use quadrant_core::{
    favorites::{Favorite, Favorites},
    install::{plan::InstallPlan, several::SeveralPlan},
    models::{ModSource, ModType, stated_version},
    providers::Project,
};

use crate::{
    Ctx, args,
    content::note_absent,
    i18n,
    look::table,
    modpack::find_modpack,
    mods::{ModRef, describe_plan, explain_installed},
    output::{Report, date},
};

#[derive(Debug, Subcommand)]
pub enum FavoritesCommand {
    /// List them, what was added last first.
    List {
        /// Only mod, resourcepack, shaderpack, modpack or datapack
        #[arg(long = "type", value_parser = args::content_type)]
        mod_type: Option<ModType>,
    },
    /// Add a project.
    Add(ModRef),
    /// Remove a project, from whichever provider it is.
    Remove {
        /// Project ids or slugs.
        #[arg(required = true, value_name = "ID")]
        ids: Vec<String>,
        /// Only what is from curseforge (cf) or modrinth (mr)
        #[arg(long, value_parser = args::source)]
        source: Option<ModSource>,
    },
    /// Add favorites to a modpack, with what they need.
    Install(InstallFavorites),
}

#[derive(Debug, Args)]
pub struct InstallFavorites {
    #[arg(long)]
    modpack: String,
    /// Project ids or slugs of favorites [default: all mods, resource packs and
    /// shaders]
    #[arg(value_name = "ID")]
    ids: Vec<String>,
    /// Only mod, resourcepack or shaderpack
    #[arg(long = "type", value_parser = args::content_type, conflicts_with = "ids")]
    mod_type: Option<ModType>,
    /// Say which of them the modpack can have, and install nothing.
    #[arg(long)]
    dry_run: bool,
}

pub async fn run(command: FavoritesCommand, ctx: &Ctx) -> Result<Report> {
    match command {
        FavoritesCommand::List { mod_type } => {
            let all = Favorites::read(&ctx.host.config_values()?);
            let is_asked = |it: &&Favorite| mod_type.is_none_or(|mod_type| it.mod_type == mod_type);
            let listed: Vec<_> = all.iter().filter(is_asked).collect();
            Report::new(&listed, |listed| match listed.is_empty() {
                true => "No favorites.".to_string(),
                false => favorite_table(listed),
            })
        }
        FavoritesCommand::Add(ModRef { id, source }) => {
            let project = source.provider()?.project(&id).await?;
            let favorite = Favorite::new(&project, Utc::now())
                .ok_or_else(|| anyhow!("only what a provider has can be a favorite"))?;
            change(ctx, |favorites| favorites.add(favorite))?;
            Ok(Report::message(format!(
                "{} is one of your favorites.",
                project.name
            )))
        }
        FavoritesCommand::Remove { ids, source } => {
            let named = |it: &Favorite| source.as_ref().is_none_or(|source| it.source == *source);
            let gone = picked(ctx, &ids, named)?;
            change(ctx, |favorites| {
                gone.iter().for_each(|project| favorites.remove(project));
                Ok(())
            })?;
            Ok(Report::message(format!(
                "Removed {} from your favorites.",
                names(&gone)
            )))
        }
        FavoritesCommand::Install(asked) => install(ctx, asked).await,
    }
}

fn change(ctx: &Ctx, change: impl FnOnce(&mut Favorites) -> Result<()>) -> Result<()> {
    let mut changed = Ok(());
    ctx.host.change_settings(|values| {
        let mut favorites = Favorites::read(values);
        changed = change(&mut favorites);
        if changed.is_ok() {
            favorites.write(values);
        }
    })?;
    changed
}

/// The favorites that `ids` name among those that `may_be`.
fn picked(ctx: &Ctx, ids: &[String], may_be: impl Fn(&Favorite) -> bool) -> Result<Vec<Project>> {
    let all = Favorites::read(&ctx.host.config_values()?);
    let mut picked = Vec::new();
    for id in ids {
        let mut named = all.iter().filter(|it| it.is_called(id) && may_be(it));
        let first = named.next();
        let Some(first) = first else {
            bail!("{id} isn't one of your favorites; `quadrantmc mod favorites list` lists them");
        };
        let named = [first].into_iter().chain(named).map(Project::from);
        picked.extend(named);
    }
    Ok(picked)
}

async fn install(ctx: &Ctx, asked: InstallFavorites) -> Result<Report> {
    let modpack = find_modpack(&ctx.host, &asked.modpack).await?;
    if stated_version(&modpack.version).is_none() {
        bail!(
            "{} says no Minecraft version; set one with `modpack edit --version`",
            modpack.name
        );
    }
    let fits = |it: &Favorite| {
        it.mod_type.is_in_modpacks() && asked.mod_type.is_none_or(|asked| it.mod_type == asked)
    };
    let projects = if asked.ids.is_empty() {
        let all = Favorites::read(&ctx.host.config_values()?);
        let fitting = all.iter().filter(|it| fits(it));
        fitting.map(Project::from).collect()
    } else {
        picked(ctx, &asked.ids, |_| true)?
    };
    if projects.is_empty() {
        bail!("there are no favorites to install");
    }

    let several = ctx.host.plan_several(&modpack.name, projects).await?;
    if asked.dry_run {
        return Report::new(&several, describe_several);
    }
    for line in left_out(&several) {
        ctx.out.warn(line);
    }
    let mut failure = (!several.unavailable.is_empty()).then(|| {
        let names = several.unavailable.iter().map(|it| it.name.as_str());
        let names = names.collect::<Vec<_>>().join(", ");
        anyhow!("{} can't have {names}", modpack.name)
    });
    let plan = if several.wishes.is_empty() {
        InstallPlan::default()
    } else {
        let _progress = ctx.out.track_progress(&ctx.host);
        let wishes = &several.wishes;
        ctx.host.install_with_needed(&modpack.name, wishes).await?
    };
    note_absent(ctx, &modpack.name).await;
    failure = explain_installed(ctx, &plan).or(failure);
    let asked_for = plan.files.iter().filter(|file| file.needed_by.is_empty());
    let installed: Vec<_> = asked_for.map(|file| file.details.clone()).collect();
    let text = match installed.is_empty() {
        true => format!("Nothing new for {}.", modpack.name),
        false => format!("Installed {} into {}.", names(&installed), modpack.name),
    };
    Ok(Report::new(&plan, |_| text)?.failing_with(failure))
}

fn describe_several(several: &SeveralPlan) -> String {
    let present = (!several.present.is_empty())
        .then(|| format!("In the modpack already: {}.", names(&several.present)));
    let plan = Some(describe_plan(&several.plan)).filter(|text| !text.is_empty());
    let lines = left_out(several).into_iter().chain(present).chain(plan);
    lines.collect::<Vec<_>>().join("\n")
}

fn left_out(several: &SeveralPlan) -> Vec<String> {
    let unavailable = several.unavailable.iter().map(|it| {
        let reason = i18n::describe(anyhow!(it.reason.clone()));
        format!("Can't add {}: {reason}", it.name)
    });
    unavailable.collect()
}

fn names(projects: &[Project]) -> String {
    let names: Vec<_> = projects.iter().map(|it| it.name.as_str()).collect();
    names.join(", ")
}

fn favorite_table(favorites: &[&Favorite]) -> String {
    let rows: Vec<[String; 5]> = favorites
        .iter()
        .map(|it| {
            [
                it.name.clone(),
                args::source_name(&it.source).to_string(),
                it.id.clone(),
                it.mod_type.modrinth_name().to_string(),
                date(it.added),
            ]
        })
        .collect();
    table(["Name", "From", "ID", "Type", "Added"], &rows)
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    use quadrant_core::models::{InstalledMod, ModLoader};
    use serde_json::json;

    use super::*;
    use crate::{Cli, dispatch};

    #[tokio::test]
    async fn favorites_are_listed_removed_and_looked_at_for_a_modpack() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        for (name, version) in [("Pack", "1.21.1"), ("Bare", "-")] {
            let created = ctx
                .host
                .create_modpack(name.into(), version.into(), ModLoader::Fabric);
            created.await.unwrap();
        }
        let sodium = InstalledMod {
            name: "Sodium".into(),
            slug: "sodium".into(),
            ..InstalledMod::minimal(
                "AANobbMI".into(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/sodium.jar".into(),
            )
        };
        let liked = Favorite::new(&Project::from(&sodium), Utc::now()).unwrap();
        ctx.host.register_mod(sodium, "Pack".into()).await.unwrap();
        change(&ctx, |favorites| favorites.add(liked)).unwrap();
        let run = async |words: &str| {
            let command = ["quadrantmc", "mod", "favorites"].into_iter();
            let command = Cli::try_parse_from(command.chain(words.split_whitespace()))?.command;
            anyhow::Ok(dispatch(command, &ctx).await?.rendered(false)?.unwrap())
        };
        assert!(run("list").await.unwrap().contains("Sodium"));
        let none = run("list --type shaderpack").await.unwrap();
        assert_eq!(none, "No favorites.");
        let planned = run("install --modpack Pack --dry-run").await.unwrap();
        assert_eq!(planned, "In the modpack already: Sodium.");
        let done = run("install sodium --modpack Pack").await.unwrap();
        assert_eq!(done, "Nothing new for Pack.");
        for wrong in [
            "install sodium",
            "install sodium --type mod --modpack Pack",
            "install iris --modpack Pack",
            "install --type shaderpack --modpack Pack",
            "install --modpack Bare",
            "add sodium",
            "remove",
            "remove sodium --source cf",
        ] {
            assert!(run(wrong).await.is_err(), "{wrong}");
        }
        let gone = run("remove SODIUM").await.unwrap();
        assert_eq!(gone, "Removed Sodium from your favorites.");
        assert_eq!(run("list").await.unwrap(), "No favorites.");
    }

    /// A stand-in for Modrinth, where Lamps has a file for 1.21.1 and Fabric,
    /// and Ropes has none.
    fn modrinth() -> httpmock::MockServer {
        let server = httpmock::MockServer::start();
        let jar = "/data/LAMPS/versions/lamps-file/lamps.jar";
        let version = json!({
            "id": "lamps-file", "project_id": "LAMPS", "version_number": "1.0",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "dependencies": [],
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": { "sha1": quadrant_core::cache::file_hash(b"a jar"),
                    "sha512": concat!(
                        "62c325725324b53798beec048a1c33f38fa7300ba19081ffd9ae6ece8e194423",
                        "3c87dc41b4225341abc8db8a2ddbcef3f2e5b0094a010d4ddb22a2a7a14ad79a",
                    ) },
                "url": server.url(jar), "filename": "lamps.jar", "primary": true, "size": 5,
            }],
        });
        for (id, versions) in [("LAMPS", json!([version])), ("ROPES", json!([]))] {
            server.mock(|when, then| {
                when.path(format!("/v2/project/{id}/version"));
                then.json_body(versions);
            });
            server.mock(|when, then| {
                when.path(format!("/v2/project/{id}"));
                then.json_body(json!({
                    "id": id, "slug": id.to_lowercase(), "title": id, "project_type": "mod",
                }));
            });
        }
        server.mock(|when, then| {
            when.path(jar);
            then.body("a jar");
        });
        server
    }

    #[tokio::test]
    async fn what_a_modpack_can_have_is_installed_and_the_rest_fails_the_command() {
        let server = modrinth();
        let dir = tempfile::tempdir().unwrap();
        // No other test of this crate asks a provider or downloads anything.
        unsafe {
            std::env::set_var("QUADRANT_TEST_MODRINTH_API_BASE", server.base_url());
            std::env::set_var("QUADRANT_TEST_CACHE_DIR", dir.path().join("cache"));
        }
        let ctx = Ctx::in_dir(dir.path());
        let created = ctx
            .host
            .create_modpack("Pack".into(), "1.21.1".into(), ModLoader::Fabric);
        created.await.unwrap();
        let run = async |words: &str| {
            let command = ["quadrantmc", "mod", "favorites"].into_iter();
            let command = Cli::try_parse_from(command.chain(words.split_whitespace()))?.command;
            dispatch(command, &ctx).await
        };
        for id in ["LAMPS", "ROPES"] {
            run(&format!("add {id} --source mr")).await.unwrap();
        }
        let done = run("install --modpack Pack").await.unwrap();
        let said = done.rendered(false).unwrap().unwrap();
        assert_eq!(said, "Installed LAMPS into Pack.");
        // Printing it is what gives the command its exit status.
        let failure = ctx.out.print(done).unwrap_err();
        assert_eq!(failure.to_string(), "Pack can't have ROPES");
        assert!(dir.path().join("mc/modpacks/Pack/lamps.jar").is_file());
        let pack = find_modpack(&ctx.host, "Pack").await.unwrap();
        let listed: Vec<_> = pack.mods.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(listed, ["LAMPS"]);
        let again = run("install lamps --modpack Pack").await.unwrap();
        ctx.out.print(again).unwrap();
    }
}
