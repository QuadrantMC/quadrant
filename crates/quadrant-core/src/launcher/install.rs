//! Getting everything a version needs onto the disk, or finding it there.

use std::path::PathBuf;

use super::{
    assets::{self, Assets},
    files::{self, Check, Transfer},
    java::{self, Java},
    library::{self, LibraryFile},
    natives,
    platform::Platform,
    shared::Shared,
    version::{JavaRequirement, Version},
};
use crate::{Result, models::JavaChoice};

/// What an install is getting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The files that say what a version needs.
    Version,
    /// The game and its libraries.
    Game,
    Assets,
    Java,
}

/// How far an install has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallProgress {
    pub step: Step,
    pub transfer: Transfer,
}

/// Who hears of an [`InstallProgress`]. Called from any thread, a few times a
/// second.
pub type OnProgress<'a> = &'a (dyn Fn(InstallProgress) + Send + Sync);

/// A version whose files are all there.
#[derive(Debug, Clone)]
pub struct Installed {
    pub version: Version,
    /// What it runs as here, which is also what its Java has to be made for.
    pub platform: Platform,
    /// Without the game's own jar, which comes last.
    pub libraries: Vec<LibraryFile>,
    pub client_jar: PathBuf,
    /// `${natives_directory}`.
    pub natives: PathBuf,
    pub assets: Assets,
    /// `${path}` in the argument of the version's log config.
    pub log_config: Option<PathBuf>,
}

/// Installs the version `id` for this computer. A loader's version file has to
/// be there already.
pub async fn install_version(
    shared: &Shared,
    id: &str,
    check: Check,
    report: OnProgress<'_>,
) -> Result<Installed> {
    install_version_on(shared, id, Platform::current(), check, report).await
}

async fn install_version_on(
    shared: &Shared,
    id: &str,
    computer: &Platform,
    check: Check,
    report: OnProgress<'_>,
) -> Result<Installed> {
    let step = |step| move |transfer| report(InstallProgress { step, transfer });
    report(InstallProgress {
        step: Step::Version,
        transfer: Transfer::default(),
    });
    let version = Version::load(shared, id).await?;
    let platform = library::platform_for(&version.libraries, computer)?;
    let picked = library::pick(shared, &version.libraries, &platform)?;

    let client_jar = shared.client_jar(&version.minecraft)?;
    let mut jobs = vec![version.client.job(client_jar.clone())?];
    jobs.extend(picked.jobs().cloned());
    let mut log_config = None;
    if let Some(config) = &version.log_config {
        let name = super::paths::file_name(&config.file.id)?;
        let path = shared.assets().join("log_configs").join(name);
        jobs.push(config.file.file.job(path.clone())?);
        log_config = Some(path);
    }
    files::fetch_all(jobs, check, &step(Step::Game)).await?;
    let natives = natives::unpack(shared, id, &platform, &picked.natives, check).await?;
    let assets = assets::install(shared, &version.asset_index, check, &step(Step::Assets)).await?;
    Ok(Installed {
        version,
        platform,
        libraries: picked.classpath,
        client_jar,
        natives,
        assets,
        log_config,
    })
}

/// Installs the Java that `choice` means for a version that asks for
/// `required` and runs as `platform`.
pub async fn install_java(
    shared: &Shared,
    choice: &JavaChoice,
    required: &JavaRequirement,
    platform: &Platform,
    check: Check,
    report: OnProgress<'_>,
) -> Result<Java> {
    let report = |transfer| {
        report(InstallProgress {
            step: Step::Java,
            transfer,
        })
    };
    java::install(shared, choice, required, platform, check, &report).await
}
