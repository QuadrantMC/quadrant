//! The mods that are on, each with the others that bring what it needs on a
//! dedicated server.

use std::path::Path;

use super::PackNeeds;
use crate::models::Side;

pub(crate) struct ServerMod<'a> {
    pub name: &'a str,
    pub path: &'a Path,
    /// Where it does something, if its jar says so.
    pub side: Option<Side>,
    /// For each thing it needs, the places of the mods that bring it. What no
    /// mod brings isn't among them.
    pub needs: Vec<Vec<usize>>,
}

impl PackNeeds {
    pub(crate) fn on_a_server(&self) -> Vec<ServerMod<'_>> {
        let on: Vec<_> = self.mods.iter().filter(|it| it.is_on).collect();
        let bringing = |need| {
            let places = on.iter().enumerate();
            let places = places.filter(|(_, it)| it.jar.brings(need));
            places.map(|(place, _)| place).collect::<Vec<_>>()
        };
        on.iter()
            .map(|it| ServerMod {
                name: &it.name,
                path: &it.path,
                side: it.jar.side,
                needs: (it.jar.server_needs.iter().map(bringing))
                    .filter(|places| !places.is_empty())
                    .collect(),
            })
            .collect()
    }
}
