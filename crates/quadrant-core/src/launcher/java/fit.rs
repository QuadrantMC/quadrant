//! Whether the Java that the user chose runs a Minecraft version, known before
//! anything big is downloaded.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::check::check;
use crate::{
    Result,
    launcher::{shared::Shared, version::Version},
    models::JavaChoice,
};

/// A chosen Java that a Minecraft version isn't known to run with.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WrongJava {
    pub minecraft_version: String,
    /// The version of Java it takes. Only for 8 does it have to be this one, a
    /// later one runs everything else too.
    pub needed: u32,
    pub chosen: u32,
}

/// What is wrong with `choice` for `minecraft_version`. Quadrant's own choice
/// always fits.
pub async fn misfit(
    shared: &Shared,
    minecraft_version: &str,
    choice: &JavaChoice,
) -> Result<Option<WrongJava>> {
    let chosen = match choice {
        JavaChoice::Automatic { .. } => return Ok(None),
        JavaChoice::Managed { major, .. } => *major,
        JavaChoice::Path { path } => check(Path::new(path)).await?.major,
    };
    let required = Version::load(shared, minecraft_version).await?.java;
    let wrong = WrongJava {
        minecraft_version: minecraft_version.to_string(),
        needed: required.major,
        chosen,
    };
    Ok((!required.accepts(chosen)).then_some(wrong))
}
