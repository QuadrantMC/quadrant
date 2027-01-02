//! The mods that are on, each with the others that bring what it needs on a
//! dedicated server.

use std::path::Path;

use super::{Need, PackNeeds};
use crate::models::Side;

pub(crate) struct ServerMod<'a> {
    pub name: &'a str,
    pub path: &'a Path,
    /// Where it does something, if its jar says so.
    pub side: Option<Side>,
    pub seems_client: bool,
    /// For each thing it needs, the places of the mods that bring it. What no
    /// mod brings is in [`Self::lacks`].
    pub needs: Vec<Vec<usize>>,
    /// By the ids in jars.
    pub lacks: Vec<String>,
}

impl PackNeeds {
    pub(crate) fn on_a_server(&self) -> Vec<ServerMod<'_>> {
        let on: Vec<_> = self.mods.iter().filter(|it| it.is_on).collect();
        let bringing = |need: &Need| {
            let places = on.iter().enumerate();
            let places = places.filter(|(_, it)| it.jar.brings_to_server(need));
            places.map(|(place, _)| place).collect::<Vec<_>>()
        };
        on.iter()
            .map(|it| ServerMod {
                name: &it.name,
                path: &it.path,
                side: it.jar.side,
                seems_client: it.jar.seems_client,
                lacks: (it.jar.server_needs.iter())
                    .filter(|need| bringing(need).is_empty())
                    .map(|need| need.name().to_string())
                    .collect(),
                needs: (it.jar.server_needs.iter().map(bringing))
                    .filter(|places| !places.is_empty())
                    .collect(),
            })
            .collect()
    }
}
