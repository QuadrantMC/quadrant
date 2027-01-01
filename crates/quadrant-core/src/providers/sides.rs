//! Where mods do something, as their websites have it: only for who plays, or
//! on a server too.

use std::collections::HashMap;

use futures::join;

use super::{Provider, UnknownJar, curseforge, modrinth, on_curseforge, on_modrinth};
use crate::{Result, models::Side};

/// What the websites say of some files, by their SHA-1.
#[derive(Debug, Default)]
pub(crate) struct Sides {
    pub found: HashMap<String, (Provider, Side)>,
    /// Who didn't answer.
    pub silent: Vec<Provider>,
}

/// Asks `providers` about `jars`. Where both know a file, Modrinth's word
/// counts: there somebody chose it for the whole project, and CurseForge has a
/// mark that authors can leave out.
pub(crate) async fn sides_of(jars: &[UnknownJar], providers: &[Provider]) -> Sides {
    let asks = |provider| providers.contains(&provider) && !jars.is_empty();
    let (curseforge, modrinth) = join!(
        async {
            match asks(Provider::CurseForge) {
                true => of_curseforge(jars).await,
                false => Ok(HashMap::new()),
            }
        },
        async {
            match asks(Provider::Modrinth) {
                true => of_modrinth(jars).await,
                false => Ok(HashMap::new()),
            }
        }
    );
    let mut sides = Sides::default();
    for (provider, answer) in [
        (Provider::CurseForge, curseforge),
        (Provider::Modrinth, modrinth),
    ] {
        match answer {
            Ok(found) => {
                let found = found.into_iter();
                let found = found.map(|(sha1, side)| (sha1, (provider, side)));
                sides.found.extend(found);
            }
            Err(error) => {
                log::warn!("{provider:?} doesn't say which mods a server needs: {error:#}");
                sides.silent.push(provider);
            }
        }
    }
    sides
}

async fn of_modrinth(jars: &[UnknownJar]) -> Result<HashMap<String, Side>> {
    let sha1s: Vec<_> = jars.iter().map(|jar| jar.sha1.as_str()).collect();
    let published = on_modrinth(&sha1s).await?;
    let mut projects: Vec<_> = published.values().map(|it| it.project.clone()).collect();
    projects.sort();
    projects.dedup();
    let sides = modrinth::sides(&projects).await?;
    let known = published.into_iter();
    Ok(known
        .filter_map(|(sha1, it)| Some((sha1, *sides.get(&it.project)?)))
        .collect())
}

async fn of_curseforge(jars: &[UnknownJar]) -> Result<HashMap<String, Side>> {
    let published = on_curseforge(jars).await?;
    let files: Vec<_> = published.values().map(|it| it.file).collect();
    let sides = curseforge::sides(&files).await?;
    let known = published.into_iter();
    Ok(known
        .filter_map(|(sha1, it)| Some((sha1, *sides.get(&it.file)?)))
        .collect())
}
